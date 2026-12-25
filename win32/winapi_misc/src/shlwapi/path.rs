// SPDX-License-Identifier: Apache-2.0
//! Common Shell Path helpers (`PathAppendA/W`, `PathCombineA/W`, `PathCanonicalizeA/W`,
//! `PathFileExistsA/W`, `PathRemoveFileSpecA`, `PathAddBackslashA/W`, `PathFindFileNameW`,
//! `PathFindExtensionW`, `PathRemoveExtensionA/W`, `PathIsUNCW`, `PathStripToRootW`,
//! `PathIsRelativeA/W`, `PathSkipRootA/W`, `PathStripPathA/W`).
// provenance-default: wine-informed

use runtime::Context;

use crate::kernel32;

const MAX_PATH: usize = 260;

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

fn write_a(ctx: &mut Context, dst: u32, s: &[u8]) {
    let mut b = s.to_vec();
    b.push(0);
    let _ = crate::guest::write_user(&mut ctx.memory, dst, &b);
}

fn write_w(ctx: &mut Context, dst: u32, s: &[u16]) {
    let bytes: Vec<u8> = s
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let _ = crate::guest::write_user(&mut ctx.memory, dst, &bytes);
}

fn is_drive_w(s: &[u16]) -> bool {
    s.first()
        .is_some_and(|&c| c < 0x80 && (c as u8).is_ascii_alphabetic())
        && s.get(1) == Some(&(b':' as u16))
}

fn root_len_w(s: &[u16]) -> usize {
    if s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16]) {
        // UNC: \\server\share\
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
    if is_drive_w(s) {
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

/// Canonicalize a path in UTF-16 (resolving `.` and `..` components).
// Wine: dlls/kernelbase/path.c PathCanonicalizeW
fn canonicalize_w(src: &[u16]) -> Option<Vec<u16>> {
    if src.is_empty() {
        return Some(vec![b'\\' as u16]);
    }
    let root = root_len_w(src);
    let prefix = src.get(..root).unwrap_or(&[]);
    let body = src.get(root..).unwrap_or(&[]);
    let mut parts: Vec<&[u16]> = Vec::new();
    let mut had_trailing_slash = body.last() == Some(&(b'\\' as u16));
    for comp in body.split(|&c| c == b'\\' as u16) {
        if comp.is_empty() {
            continue;
        }
        if comp == [b'.' as u16] {
            continue;
        }
        if comp == [b'.' as u16, b'.' as u16] {
            if parts
                .last()
                .is_some_and(|p| *p != [b'.' as u16, b'.' as u16])
            {
                parts.pop();
            } else if root == 0 {
                parts.push(comp);
            }
        } else {
            parts.push(comp);
        }
    }
    if parts.is_empty() {
        had_trailing_slash = false;
    }
    let mut out = prefix.to_vec();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            out.push(b'\\' as u16);
        }
        out.extend_from_slice(part);
    }
    if had_trailing_slash && out.last() != Some(&(b'\\' as u16)) {
        out.push(b'\\' as u16);
    }
    if out.len() >= MAX_PATH {
        return None;
    }
    Some(out)
}

fn combine_w(dir: Option<&[u16]>, file: Option<&[u16]>) -> Option<Vec<u16>> {
    let d = dir.unwrap_or(&[]);
    let f = file.unwrap_or(&[]);
    if d.is_empty() && f.is_empty() {
        return None;
    }
    let combined = if f.is_empty() {
        d.to_vec()
    } else if d.is_empty() || root_len_w(f) > 0 {
        if f.first() == Some(&(b'\\' as u16)) && f.get(1) != Some(&(b'\\' as u16)) && is_drive_w(d)
        {
            let mut v = d.get(..2).unwrap_or(&[]).to_vec();
            v.extend_from_slice(f);
            v
        } else {
            f.to_vec()
        }
    } else {
        let mut v = d.to_vec();
        if v.last() != Some(&(b'\\' as u16)) {
            v.push(b'\\' as u16);
        }
        v.extend_from_slice(f);
        v
    };
    canonicalize_w(&combined)
}

/// PathFindFileNameW: start of filename component in UTF-16 path, or NULL.
// Wine: dlls/kernelbase/path.c PathFindFileNameW
#[win32_derive::dllexport]
pub fn PathFindFileNameW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_w(ctx, pszPath) else {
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
#[win32_derive::dllexport]
pub fn PathFindExtensionW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_w(ctx, pszPath) else {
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
    if ext != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, ext, &[0u8]);
    }
}

/// PathRemoveExtensionW: truncates the extension from a UTF-16 path in place.
// Wine: dlls/kernelbase/path.c PathRemoveExtensionW
#[win32_derive::dllexport]
pub fn PathRemoveExtensionW(ctx: &mut Context, pszPath: u32) {
    let ext = PathFindExtensionW(ctx, pszPath);
    if ext != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, ext, &[0u8, 0u8]);
    }
}

/// PathIsUNCW: TRUE if UTF-16 path starts with "\\\\".
// Wine: dlls/kernelbase/path.c PathIsUNCW
#[win32_derive::dllexport]
pub fn PathIsUNCW(ctx: &mut Context, pszPath: u32) -> bool {
    read_w(ctx, pszPath).is_some_and(|s| s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16]))
}

/// PathStripToRootW: cuts a UTF-16 path to its root ("C:\\" or "\\\\server\\share"), FALSE if it has none.
// Wine: dlls/kernelbase/path.c PathStripToRootW
#[win32_derive::dllexport]
pub fn PathStripToRootW(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(s) = read_w(ctx, pszPath) else {
        return false;
    };
    let mut root = root_len_w(&s);
    if root == 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pszPath, &[0u8, 0u8]);
        return false;
    }
    if s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16])
        && root > 2
        && s.get(root.saturating_sub(1)) == Some(&(b'\\' as u16))
    {
        root = root.saturating_sub(1);
    }
    let at = pszPath.wrapping_add((root as u32).wrapping_mul(2));
    let _ = crate::guest::write_user(&mut ctx.memory, at, &[0u8, 0u8]);
    true
}

/// PathIsRelativeA: TRUE if ANSI path is NULL, empty, or has no root.
// Wine: dlls/kernelbase/path.c PathIsRelativeA
#[win32_derive::dllexport]
pub fn PathIsRelativeA(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(s) = read_a(ctx, pszPath) else {
        return true;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    root_len_w(&w) == 0
}

/// PathIsRelativeW: TRUE if UTF-16 path is NULL, empty, or has no root.
// Wine: dlls/kernelbase/path.c PathIsRelativeW
#[win32_derive::dllexport]
pub fn PathIsRelativeW(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(w) = read_w(ctx, pszPath) else {
        return true;
    };
    root_len_w(&w) == 0
}

/// PathSkipRootA: returns pointer past the root component, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootA
#[win32_derive::dllexport]
pub fn PathSkipRootA(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_a(ctx, pszPath) else {
        return 0;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    let r = root_len_w(&w);
    if r == 0 {
        0
    } else {
        pszPath.wrapping_add(r as u32)
    }
}

/// PathSkipRootW: returns pointer past the root component, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootW
#[win32_derive::dllexport]
pub fn PathSkipRootW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(w) = read_w(ctx, pszPath) else {
        return 0;
    };
    let r = root_len_w(&w);
    if r == 0 {
        0
    } else {
        pszPath.wrapping_add((r as u32).wrapping_mul(2))
    }
}

/// PathStripPathA: removes the directory portion from an ANSI path in place.
// Wine: dlls/kernelbase/path.c PathStripPathA
#[win32_derive::dllexport]
pub fn PathStripPathA(ctx: &mut Context, pszPath: u32) {
    let fname = super::PathFindFileNameA(ctx, pszPath);
    if fname != 0 && fname != pszPath {
        if let Some(s) = read_a(ctx, fname) {
            write_a(ctx, pszPath, &s);
        }
    }
}

/// PathStripPathW: removes the directory portion from a UTF-16 path in place.
// Wine: dlls/kernelbase/path.c PathStripPathW
#[win32_derive::dllexport]
pub fn PathStripPathW(ctx: &mut Context, pszPath: u32) {
    let fname = PathFindFileNameW(ctx, pszPath);
    if fname != 0 && fname != pszPath {
        if let Some(s) = read_w(ctx, fname) {
            write_w(ctx, pszPath, &s);
        }
    }
}

/// PathAddBackslashA: appends '\\' to an ANSI path if not already ending with '\\', returning
/// pointer to the terminating NUL (or NULL if buffer would exceed MAX_PATH).
// Wine: dlls/kernelbase/path.c PathAddBackslashA
#[win32_derive::dllexport]
pub fn PathAddBackslashA(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(mut s) = read_a(ctx, pszPath) else {
        return 0;
    };
    if s.is_empty() {
        return pszPath;
    }
    if s.last() != Some(&b'\\') {
        if s.len().saturating_add(1) >= MAX_PATH {
            return 0;
        }
        s.push(b'\\');
        write_a(ctx, pszPath, &s);
    }
    pszPath.wrapping_add(s.len() as u32)
}

/// PathAddBackslashW: appends '\\' to a UTF-16 path if not already ending with '\\'.
// Wine: dlls/kernelbase/path.c PathAddBackslashW
#[win32_derive::dllexport]
pub fn PathAddBackslashW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(mut s) = read_w(ctx, pszPath) else {
        return 0;
    };
    if s.is_empty() {
        return pszPath;
    }
    if s.last() != Some(&(b'\\' as u16)) {
        if s.len().saturating_add(1) >= MAX_PATH {
            return 0;
        }
        s.push(b'\\' as u16);
        write_w(ctx, pszPath, &s);
    }
    pszPath.wrapping_add((s.len() as u32).wrapping_mul(2))
}

/// PathRemoveFileSpecA: removes the trailing file name and backslash from an ANSI path.
// Wine: dlls/kernelbase/path.c PathRemoveFileSpecA
#[win32_derive::dllexport]
pub fn PathRemoveFileSpecA(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(s) = read_a(ctx, pszPath) else {
        return false;
    };
    let w: Vec<u16> = s.iter().map(|&b| u16::from(b)).collect();
    let Some(cut) = super::wide::remove_file_spec_pub(&w) else {
        return false;
    };
    crate::guest::write_user(&mut ctx.memory, pszPath.wrapping_add(cut as u32), &[0u8])
}

/// PathCanonicalizeA: canonicalizes `.` and `..` in an ANSI path into `pszBuf`.
// Wine: dlls/kernelbase/path.c PathCanonicalizeA
#[win32_derive::dllexport]
pub fn PathCanonicalizeA(ctx: &mut Context, pszBuf: u32, pszPath: u32) -> bool {
    if pszBuf == 0 || pszPath == 0 {
        kernel32::set_last_error(87);
        return false;
    }
    let Some(s) = read_a(ctx, pszPath) else {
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
    write_a(ctx, pszBuf, &out_a);
    true
}

/// PathCanonicalizeW: canonicalizes `.` and `..` in a UTF-16 path into `pszBuf`.
// Wine: dlls/kernelbase/path.c PathCanonicalizeW
#[win32_derive::dllexport]
pub fn PathCanonicalizeW(ctx: &mut Context, pszBuf: u32, pszPath: u32) -> bool {
    if pszBuf == 0 || pszPath == 0 {
        kernel32::set_last_error(87);
        return false;
    }
    let Some(w) = read_w(ctx, pszPath) else {
        return false;
    };
    let Some(out_w) = canonicalize_w(&w) else {
        return false;
    };
    write_w(ctx, pszBuf, &out_w);
    true
}

/// PathCombineA: combines directory and relative file path into `pszDest`.
// Wine: dlls/kernelbase/path.c PathCombineA
#[win32_derive::dllexport]
pub fn PathCombineA(ctx: &mut Context, pszDest: u32, pszDir: u32, pszFile: u32) -> u32 {
    if pszDest == 0 {
        return 0;
    }
    let d = read_a(ctx, pszDir).map(|b| {
        b.into_iter()
            .map(kernel32::cp1252_to_unicode)
            .collect::<Vec<_>>()
    });
    let f = read_a(ctx, pszFile).map(|b| {
        b.into_iter()
            .map(kernel32::cp1252_to_unicode)
            .collect::<Vec<_>>()
    });
    let Some(out_w) = combine_w(d.as_deref(), f.as_deref()) else {
        let _ = crate::guest::write_user(&mut ctx.memory, pszDest, &[0u8]);
        return 0;
    };
    let out_a: Vec<u8> = out_w
        .into_iter()
        .map(super::string::unicode_to_cp1252)
        .collect();
    write_a(ctx, pszDest, &out_a);
    pszDest
}

/// PathCombineW: wide variant of PathCombineA.
// Wine: dlls/kernelbase/path.c PathCombineW
#[win32_derive::dllexport]
pub fn PathCombineW(ctx: &mut Context, pszDest: u32, pszDir: u32, pszFile: u32) -> u32 {
    if pszDest == 0 {
        return 0;
    }
    let d = read_w(ctx, pszDir);
    let f = read_w(ctx, pszFile);
    let Some(out_w) = combine_w(d.as_deref(), f.as_deref()) else {
        let _ = crate::guest::write_user(&mut ctx.memory, pszDest, &[0u8, 0u8]);
        return 0;
    };
    write_w(ctx, pszDest, &out_w);
    pszDest
}

/// PathAppendA: appends `pszMore` to `pszPath` (inserting '\\' as needed and canonicalizing).
// Wine: dlls/kernelbase/path.c PathAppendA
#[win32_derive::dllexport]
pub fn PathAppendA(ctx: &mut Context, pszPath: u32, pszMore: u32) -> bool {
    if pszPath == 0 || pszMore == 0 {
        return false;
    }
    let Some(d_a) = read_a(ctx, pszPath) else {
        return false;
    };
    let Some(m_a) = read_a(ctx, pszMore) else {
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
        return false;
    };
    let out_a: Vec<u8> = out_w
        .into_iter()
        .map(super::string::unicode_to_cp1252)
        .collect();
    write_a(ctx, pszPath, &out_a);
    true
}

/// PathAppendW: wide variant of PathAppendA.
// Wine: dlls/kernelbase/path.c PathAppendW
#[win32_derive::dllexport]
pub fn PathAppendW(ctx: &mut Context, pszPath: u32, pszMore: u32) -> bool {
    if pszPath == 0 || pszMore == 0 {
        return false;
    }
    let Some(d_w) = read_w(ctx, pszPath) else {
        return false;
    };
    let Some(m_w) = read_w(ctx, pszMore) else {
        return false;
    };
    let m_trim: Vec<u16> = if m_w.get(..2) == Some(&[b'\\' as u16, b'\\' as u16]) {
        m_w
    } else {
        m_w.into_iter().skip_while(|&c| c == b'\\' as u16).collect()
    };
    let Some(out_w) = combine_w(Some(&d_w), Some(&m_trim)) else {
        return false;
    };
    write_w(ctx, pszPath, &out_w);
    true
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
