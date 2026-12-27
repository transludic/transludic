// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// is_unc_server_share_w, is_relative_w, skip_root_w, PathFindFileNameW, PathFindExtensionW, PathAppendA, PathAppendW follow Wine's dlls/kernelbase/path.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Common Shell Path helpers (`PathAppendA/W`, `PathCombineA/W`, `PathCanonicalizeA/W`,
//! `PathFileExistsA/W`, `PathRemoveFileSpecA`, `PathAddBackslashA/W`, `PathFindFileNameW`,
//! `PathFindExtensionW`, `PathRemoveExtensionA/W`, `PathIsUNCW`, `PathStripToRootW`,
//! `PathIsRelativeA/W`, `PathSkipRootA/W`, `PathStripPathA/W`).
// provenance-default: wine-informed

use runtime::Context;

use super::path_wine::{canonicalize_w, combine_w};
use crate::kernel32;

pub(super) const MAX_PATH: usize = 260;

/// Read a NUL-terminated ANSI string from guest user memory.
/// Returns `Ok(None)` when `p == 0`, `Err(())` (and logs `bad_pointer`) on unreadable/null-page address.
fn read_a_opt(ctx: &Context, call: &str, p: u32) -> Result<Option<Vec<u8>>, ()> {
    if p == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut at = p;
    loop {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 1).and_then(|s| s.first().copied())
        else {
            crate::guest::bad_pointer(call, p);
            return Err(());
        };
        if b == 0 {
            return Ok(Some(out));
        }
        out.push(b);
        let Some(next) = at.checked_add(1) else {
            crate::guest::bad_pointer(call, p);
            return Err(());
        };
        at = next;
    }
}

/// Read a NUL-terminated UTF-16 string from guest user memory.
/// Returns `Ok(None)` when `p == 0`, `Err(())` (and logs `bad_pointer`) on unreadable/null-page address.
fn read_w_opt(ctx: &Context, call: &str, p: u32) -> Result<Option<Vec<u16>>, ()> {
    if p == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut at = p;
    loop {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 2) else {
            crate::guest::bad_pointer(call, p);
            return Err(());
        };
        let Some(u) = b
            .first()
            .zip(b.get(1))
            .map(|(&lo, &hi)| u16::from_le_bytes([lo, hi]))
        else {
            crate::guest::bad_pointer(call, p);
            return Err(());
        };
        if u == 0 {
            return Ok(Some(out));
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            crate::guest::bad_pointer(call, p);
            return Err(());
        };
        at = next;
    }
}

fn read_a(ctx: &Context, call: &str, p: u32) -> Option<Vec<u8>> {
    read_a_opt(ctx, call, p).ok().flatten()
}

fn read_w(ctx: &Context, call: &str, p: u32) -> Option<Vec<u16>> {
    read_w_opt(ctx, call, p).ok().flatten()
}

fn write_a(ctx: &mut Context, call: &str, dst: u32, s: &[u8]) -> bool {
    let mut b = s.to_vec();
    b.push(0);
    if !crate::guest::write_user(&mut ctx.memory, dst, &b) {
        crate::guest::bad_pointer(call, dst);
        return false;
    }
    true
}

fn write_w(ctx: &mut Context, call: &str, dst: u32, s: &[u16]) -> bool {
    let bytes: Vec<u8> = s
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    if !crate::guest::write_user(&mut ctx.memory, dst, &bytes) {
        crate::guest::bad_pointer(call, dst);
        return false;
    }
    true
}

pub(super) fn is_unc_w(s: &[u16]) -> bool {
    s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16])
}

/// Wine: dlls/kernelbase/path.c PathIsUNCServerShareW (`\\` followed by exactly one `\`).
// provenance: wine-port dlls/kernelbase/path.c PathIsUNCServerShareW (LGPL-2.1-or-later)
pub(super) fn is_unc_server_share_w(s: &[u16]) -> bool {
    if !is_unc_w(s) {
        return false;
    }
    let mut slashes = 0usize;
    for &c in s.get(2..).unwrap_or(&[]) {
        if c == b'\\' as u16 {
            slashes = slashes.saturating_add(1);
            if slashes > 1 {
                return false;
            }
        }
    }
    slashes == 1
}

/// Wine: dlls/kernelbase/path.c PathIsRelativeW.
// provenance: wine-port dlls/kernelbase/path.c PathIsRelativeW (LGPL-2.1-or-later)
pub(super) fn is_relative_w(s: &[u16]) -> bool {
    if s.is_empty() {
        return true;
    }
    !(s.first() == Some(&(b'\\' as u16)) || s.get(1) == Some(&(b':' as u16)))
}

fn root_len_w(s: &[u16]) -> usize {
    if is_unc_w(s) {
        let rest = s.get(2..).unwrap_or(&[]);
        let mut idx = 2usize;
        if let Some(p1) = rest.iter().position(|&c| c == b'\\' as u16) {
            idx = idx.saturating_add(p1).saturating_add(1);
            if let Some(rest2) = s.get(idx..) {
                if let Some(p2) = rest2.iter().position(|&c| c == b'\\' as u16) {
                    return idx.saturating_add(p2).saturating_add(1);
                }
            }
            return s.len();
        }
        return s.len();
    }
    if s.first()
        .is_some_and(|&c| c < 0x80 && (c as u8).is_ascii_alphabetic())
        && s.get(1) == Some(&(b':' as u16))
    {
        if s.get(2) == Some(&(b'\\' as u16)) {
            3
        } else {
            2
        }
    } else if s.first() == Some(&(b'\\' as u16)) {
        1
    } else {
        0
    }
}

/// Strip a UTF-16 path in place to its root ("C:\\", "\\\\server\\share", "\\"), returning false
/// and clearing it if it has no root.
// Wine: dlls/kernelbase/path.c PathStripToRootW
pub(super) fn strip_to_root_vec(s: &mut Vec<u16>) -> bool {
    let mut root = root_len_w(s);
    if root == 0 {
        s.clear();
        return false;
    }
    if is_unc_w(s) && root > 2 && s.get(root.saturating_sub(1)) == Some(&(b'\\' as u16)) {
        root = root.saturating_sub(1);
    }
    s.truncate(root);
    true
}

/// Offset past the root for `PathSkipRootA/W`: accepts only `X:\` and `\\server\share\`.
// Wine: dlls/kernelbase/path.c PathSkipRootA, PathSkipRootW
// provenance: wine-port dlls/kernelbase/path.c PathSkipRootW (LGPL-2.1-or-later)
fn skip_root_w(s: &[u16]) -> Option<usize> {
    if s.is_empty() {
        return None;
    }
    if is_unc_w(s) {
        let after_unc = s.get(2..)?;
        let slash1 = after_unc.iter().position(|&c| c == b'\\' as u16)?;
        let share_start = 2usize.checked_add(slash1)?.checked_add(1)?;
        let after_server = s.get(share_start..)?;
        let slash2 = after_server.iter().position(|&c| c == b'\\' as u16)?;
        return share_start.checked_add(slash2)?.checked_add(1);
    }
    if s.get(1) == Some(&(b':' as u16)) && s.get(2) == Some(&(b'\\' as u16)) {
        return Some(3);
    }
    None
}

/// PathFindFileNameW: start of filename component in UTF-16 path, or NULL.
// Wine: dlls/kernelbase/path.c PathFindFileNameW
// provenance: wine-port dlls/kernelbase/path.c PathFindFileNameW (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn PathFindFileNameW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_w(ctx, "PathFindFileNameW", pszPath) else {
        return 0;
    };
    let mut last = 0usize;
    for (i, w) in s.windows(2).enumerate() {
        if let [c, next] = *w {
            if (c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16)
                && next != b'\\' as u16
                && next != b'/' as u16
            {
                last = i.saturating_add(1);
            }
        }
    }
    pszPath.wrapping_add((last as u32).wrapping_mul(2))
}

/// PathFindExtensionW: pointer to extension '.' in UTF-16 path, or its NUL terminator, or NULL.
// Wine: dlls/kernelbase/path.c PathFindExtensionW
// provenance: wine-port dlls/kernelbase/path.c PathFindExtensionW (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn PathFindExtensionW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_w(ctx, "PathFindExtensionW", pszPath) else {
        return 0;
    };
    let mut dot = None;
    for (i, &c) in s.iter().enumerate() {
        if c == b'\\' as u16 || c == b' ' as u16 {
            dot = None;
        } else if c == b'.' as u16 {
            dot = Some(i);
        }
    }
    pszPath.wrapping_add((dot.unwrap_or(s.len()) as u32).wrapping_mul(2))
}

/// PathRemoveExtensionA: truncates the extension from an ANSI path in place.
// Wine: dlls/kernelbase/path.c PathRemoveExtensionA
#[win32_derive::dllexport]
pub fn PathRemoveExtensionA(ctx: &mut Context, pszPath: u32) {
    let ext = super::PathFindExtensionA(ctx, pszPath);
    if ext != 0 && !crate::guest::write_user(&mut ctx.memory, ext, &[0u8]) {
        crate::guest::bad_pointer("PathRemoveExtensionA", ext);
    }
}

/// PathRemoveExtensionW: truncates the extension from a UTF-16 path in place.
// Wine: dlls/kernelbase/path.c PathRemoveExtensionW
#[win32_derive::dllexport]
pub fn PathRemoveExtensionW(ctx: &mut Context, pszPath: u32) {
    let ext = PathFindExtensionW(ctx, pszPath);
    if ext != 0 && !crate::guest::write_user(&mut ctx.memory, ext, &[0u8, 0u8]) {
        crate::guest::bad_pointer("PathRemoveExtensionW", ext);
    }
}

/// PathIsUNCW: TRUE if UTF-16 path starts with "\\\\".
// Wine: dlls/kernelbase/path.c PathIsUNCW
#[win32_derive::dllexport]
pub fn PathIsUNCW(ctx: &mut Context, pszPath: u32) -> bool {
    read_w(ctx, "PathIsUNCW", pszPath)
        .is_some_and(|s| s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16]))
}

/// PathStripToRootW: cuts a UTF-16 path to its root ("C:\\" or "\\\\server\\share"), FALSE if it has none.
// Wine: dlls/kernelbase/path.c PathStripToRootW
#[win32_derive::dllexport]
pub fn PathStripToRootW(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(mut s) = read_w(ctx, "PathStripToRootW", pszPath) else {
        return false;
    };
    let ok = strip_to_root_vec(&mut s);
    let at = pszPath.wrapping_add((s.len() as u32).wrapping_mul(2));
    if !crate::guest::write_user(&mut ctx.memory, at, &[0u8, 0u8]) {
        crate::guest::bad_pointer("PathStripToRootW", at);
        return false;
    }
    ok
}

/// PathIsRelativeA: TRUE if ANSI path is NULL, empty, or has no root.
// Wine: dlls/kernelbase/path.c PathIsRelativeA
#[win32_derive::dllexport]
pub fn PathIsRelativeA(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(s) = read_a(ctx, "PathIsRelativeA", pszPath) else {
        return true;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    is_relative_w(&w)
}

/// PathIsRelativeW: TRUE if UTF-16 path is NULL, empty, or has no root.
// Wine: dlls/kernelbase/path.c PathIsRelativeW
#[win32_derive::dllexport]
pub fn PathIsRelativeW(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(w) = read_w(ctx, "PathIsRelativeW", pszPath) else {
        return true;
    };
    is_relative_w(&w)
}

/// PathSkipRootA: returns pointer past `X:\` or `\\server\share\`, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootA
#[win32_derive::dllexport]
pub fn PathSkipRootA(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_a(ctx, "PathSkipRootA", pszPath) else {
        return 0;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    skip_root_w(&w).map_or(0, |r| pszPath.wrapping_add(r as u32))
}

/// PathSkipRootW: returns pointer past `X:\` or `\\server\share\`, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootW
#[win32_derive::dllexport]
pub fn PathSkipRootW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(w) = read_w(ctx, "PathSkipRootW", pszPath) else {
        return 0;
    };
    skip_root_w(&w).map_or(0, |r| pszPath.wrapping_add((r as u32).wrapping_mul(2)))
}

/// PathStripPathA: removes the directory portion from an ANSI path in place.
// Wine: dlls/kernelbase/path.c PathStripPathA
#[win32_derive::dllexport]
pub fn PathStripPathA(ctx: &mut Context, pszPath: u32) {
    let fname = super::PathFindFileNameA(ctx, pszPath);
    if fname != 0 && fname != pszPath {
        if let Some(s) = read_a(ctx, "PathStripPathA", fname) {
            let _ = write_a(ctx, "PathStripPathA", pszPath, &s);
        }
    }
}

/// PathStripPathW: removes the directory portion from a UTF-16 path in place.
// Wine: dlls/kernelbase/path.c PathStripPathW
#[win32_derive::dllexport]
pub fn PathStripPathW(ctx: &mut Context, pszPath: u32) {
    let fname = PathFindFileNameW(ctx, pszPath);
    if fname != 0 && fname != pszPath {
        if let Some(s) = read_w(ctx, "PathStripPathW", fname) {
            let _ = write_w(ctx, "PathStripPathW", pszPath, &s);
        }
    }
}

/// PathAddBackslashA: appends '\\' to an ANSI path if not already ending with '\\', returning
/// pointer to the terminating NUL (or NULL if buffer would exceed MAX_PATH).
// Wine: dlls/kernelbase/path.c PathAddBackslashA
#[win32_derive::dllexport]
pub fn PathAddBackslashA(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(mut s) = read_a(ctx, "PathAddBackslashA", pszPath) else {
        return 0;
    };
    if s.len() >= MAX_PATH {
        return 0;
    }
    if s.is_empty() {
        return pszPath;
    }
    if s.last() != Some(&b'\\') {
        if s.len().saturating_add(1) >= MAX_PATH {
            return 0;
        }
        s.push(b'\\');
        if !write_a(ctx, "PathAddBackslashA", pszPath, &s) {
            return 0;
        }
    }
    pszPath.wrapping_add(s.len() as u32)
}

/// PathAddBackslashW: appends '\\' to a UTF-16 path if not already ending with '\\'.
// Wine: dlls/kernelbase/path.c PathAddBackslashW
#[win32_derive::dllexport]
pub fn PathAddBackslashW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(mut s) = read_w(ctx, "PathAddBackslashW", pszPath) else {
        return 0;
    };
    if s.len() >= MAX_PATH {
        return 0;
    }
    if s.is_empty() {
        return pszPath;
    }
    if s.last() != Some(&(b'\\' as u16)) {
        if s.len().saturating_add(1) >= MAX_PATH {
            return 0;
        }
        s.push(b'\\' as u16);
        if !write_w(ctx, "PathAddBackslashW", pszPath, &s) {
            return 0;
        }
    }
    pszPath.wrapping_add((s.len() as u32).wrapping_mul(2))
}

/// PathRemoveFileSpecA: removes the trailing file name and backslash from an ANSI path.
// Wine: dlls/kernelbase/path.c PathRemoveFileSpecA
#[win32_derive::dllexport]
pub fn PathRemoveFileSpecA(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(s) = read_a(ctx, "PathRemoveFileSpecA", pszPath) else {
        return false;
    };
    let w: Vec<u16> = s.iter().map(|&b| u16::from(b)).collect();
    let Some(cut) = super::wide::remove_file_spec_pub(&w) else {
        return false;
    };
    let at = pszPath.wrapping_add(cut as u32);
    if !crate::guest::write_user(&mut ctx.memory, at, &[0u8]) {
        crate::guest::bad_pointer("PathRemoveFileSpecA", at);
        return false;
    }
    true
}

/// PathCanonicalizeA: canonicalizes `.` and `..` in an ANSI path into `pszBuf`.
// Wine: dlls/kernelbase/path.c PathCanonicalizeA
#[win32_derive::dllexport]
pub fn PathCanonicalizeA(ctx: &mut Context, pszBuf: u32, pszPath: u32) -> bool {
    if pszBuf != 0 && !crate::guest::write_user(&mut ctx.memory, pszBuf, &[0u8]) {
        crate::guest::bad_pointer("PathCanonicalizeA", pszBuf);
        kernel32::set_last_error(87);
        return false;
    }
    if pszBuf == 0 || pszPath == 0 {
        kernel32::set_last_error(87);
        return false;
    }
    let Some(s) = read_a(ctx, "PathCanonicalizeA", pszPath) else {
        return false;
    };
    let w: Vec<u16> = s.iter().map(|&b| kernel32::cp1252_to_unicode(b)).collect();
    let Some(out_w) = canonicalize_w(&w) else {
        return false;
    };
    let out_a: Vec<u8> = out_w
        .into_iter()
        .map(super::string::unicode_to_cp1252)
        .collect();
    write_a(ctx, "PathCanonicalizeA", pszBuf, &out_a)
}

/// PathCanonicalizeW: canonicalizes `.` and `..` in a UTF-16 path into `pszBuf`.
// Wine: dlls/kernelbase/path.c PathCanonicalizeW
#[win32_derive::dllexport]
pub fn PathCanonicalizeW(ctx: &mut Context, pszBuf: u32, pszPath: u32) -> bool {
    if pszBuf != 0 && !crate::guest::write_user(&mut ctx.memory, pszBuf, &[0u8, 0u8]) {
        crate::guest::bad_pointer("PathCanonicalizeW", pszBuf);
        kernel32::set_last_error(87);
        return false;
    }
    if pszBuf == 0 || pszPath == 0 {
        kernel32::set_last_error(87);
        return false;
    }
    let Some(w) = read_w(ctx, "PathCanonicalizeW", pszPath) else {
        return false;
    };
    let Some(out_w) = canonicalize_w(&w) else {
        return false;
    };
    write_w(ctx, "PathCanonicalizeW", pszBuf, &out_w)
}

/// PathCombineA: combines directory and relative file path into `pszDest`.
// Wine: dlls/kernelbase/path.c PathCombineA
#[win32_derive::dllexport]
pub fn PathCombineA(ctx: &mut Context, pszDest: u32, pszDir: u32, pszFile: u32) -> u32 {
    if pszDest == 0 {
        return 0;
    }
    let Ok(d_opt) = read_a_opt(ctx, "PathCombineA", pszDir) else {
        return 0;
    };
    let Ok(f_opt) = read_a_opt(ctx, "PathCombineA", pszFile) else {
        return 0;
    };
    let d = d_opt.map(|b| {
        b.into_iter()
            .map(kernel32::cp1252_to_unicode)
            .collect::<Vec<_>>()
    });
    let f = f_opt.map(|b| {
        b.into_iter()
            .map(kernel32::cp1252_to_unicode)
            .collect::<Vec<_>>()
    });
    let Some(out_w) = combine_w(d.as_deref(), f.as_deref()) else {
        if !crate::guest::write_user(&mut ctx.memory, pszDest, &[0u8]) {
            crate::guest::bad_pointer("PathCombineA", pszDest);
        }
        return 0;
    };
    let out_a: Vec<u8> = out_w
        .into_iter()
        .map(super::string::unicode_to_cp1252)
        .collect();
    if !write_a(ctx, "PathCombineA", pszDest, &out_a) {
        return 0;
    }
    pszDest
}

/// PathCombineW: wide variant of PathCombineA.
// Wine: dlls/kernelbase/path.c PathCombineW
#[win32_derive::dllexport]
pub fn PathCombineW(ctx: &mut Context, pszDest: u32, pszDir: u32, pszFile: u32) -> u32 {
    if pszDest == 0 {
        return 0;
    }
    let Ok(d) = read_w_opt(ctx, "PathCombineW", pszDir) else {
        return 0;
    };
    let Ok(f) = read_w_opt(ctx, "PathCombineW", pszFile) else {
        return 0;
    };
    let Some(out_w) = combine_w(d.as_deref(), f.as_deref()) else {
        if !crate::guest::write_user(&mut ctx.memory, pszDest, &[0u8, 0u8]) {
            crate::guest::bad_pointer("PathCombineW", pszDest);
        }
        return 0;
    };
    if !write_w(ctx, "PathCombineW", pszDest, &out_w) {
        return 0;
    }
    pszDest
}

/// PathAppendA: appends `pszMore` to `pszPath` (inserting '\\' as needed and canonicalizing).
// Wine: dlls/kernelbase/path.c PathAppendA (strips leading '\\' unless UNC, delegates to PathCombineA)
// provenance: wine-port dlls/kernelbase/path.c PathAppendA (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn PathAppendA(ctx: &mut Context, pszPath: u32, pszMore: u32) -> bool {
    if pszPath == 0 || pszMore == 0 {
        return false;
    }
    let Some(d_a) = read_a(ctx, "PathAppendA", pszPath) else {
        return false;
    };
    let Some(m_a) = read_a(ctx, "PathAppendA", pszMore) else {
        return false;
    };
    let d_w: Vec<u16> = d_a.into_iter().map(kernel32::cp1252_to_unicode).collect();
    let m_slice = if m_a.starts_with(b"\\\\") {
        m_a.as_slice()
    } else {
        let skip = m_a.iter().take_while(|&&b| b == b'\\').count();
        m_a.get(skip..).unwrap_or(&[])
    };
    let m_w: Vec<u16> = m_slice
        .iter()
        .copied()
        .map(kernel32::cp1252_to_unicode)
        .collect();
    let Some(out_w) = combine_w(Some(&d_w), Some(&m_w)) else {
        if !crate::guest::write_user(&mut ctx.memory, pszPath, &[0u8]) {
            crate::guest::bad_pointer("PathAppendA", pszPath);
        }
        return false;
    };
    let out_a: Vec<u8> = out_w
        .into_iter()
        .map(super::string::unicode_to_cp1252)
        .collect();
    write_a(ctx, "PathAppendA", pszPath, &out_a)
}

/// PathAppendW: wide variant of PathAppendA.
// Wine: dlls/kernelbase/path.c PathAppendW (strips leading '\\' unless UNC, delegates to PathCombineW)
// provenance: wine-port dlls/kernelbase/path.c PathAppendW (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn PathAppendW(ctx: &mut Context, pszPath: u32, pszMore: u32) -> bool {
    if pszPath == 0 || pszMore == 0 {
        return false;
    }
    let Some(d_w) = read_w(ctx, "PathAppendW", pszPath) else {
        return false;
    };
    let Some(m_w) = read_w(ctx, "PathAppendW", pszMore) else {
        return false;
    };
    let m_trim: Vec<u16> = if is_unc_w(&m_w) {
        m_w
    } else {
        m_w.into_iter().skip_while(|&c| c == b'\\' as u16).collect()
    };
    let Some(out_w) = combine_w(Some(&d_w), Some(&m_trim)) else {
        if !crate::guest::write_user(&mut ctx.memory, pszPath, &[0u8, 0u8]) {
            crate::guest::bad_pointer("PathAppendW", pszPath);
        }
        return false;
    };
    write_w(ctx, "PathAppendW", pszPath, &out_w)
}

/// PathFileExistsA: TRUE if the ANSI path exists on disk.
// Wine: dlls/kernelbase/path.c PathFileExistsA
#[win32_derive::dllexport]
pub fn PathFileExistsA(ctx: &mut Context, pszPath: u32) -> bool {
    if pszPath == 0 {
        return false;
    }
    kernel32::GetFileAttributesA(ctx, crate::Ptr::new(pszPath)) != u32::MAX
}

/// PathFileExistsW: TRUE if the UTF-16 path exists on disk.
// Wine: dlls/kernelbase/path.c PathFileExistsW
#[win32_derive::dllexport]
pub fn PathFileExistsW(ctx: &mut Context, pszPath: u32) -> bool {
    if pszPath == 0 {
        return false;
    }
    kernel32::GetFileAttributesW(ctx, crate::Ptr::new(pszPath)) != u32::MAX
}
