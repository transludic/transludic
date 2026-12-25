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

fn is_unc_w(s: &[u16]) -> bool {
    s.get(..2) == Some(&[b'\\' as u16, b'\\' as u16])
}

/// Wine: dlls/kernelbase/path.c PathIsUNCServerShareW (`\\` followed by exactly one `\`).
fn is_unc_server_share_w(s: &[u16]) -> bool {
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
fn is_relative_w(s: &[u16]) -> bool {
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
fn strip_to_root_vec(s: &mut Vec<u16>) -> bool {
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

/// Canonicalize a path in UTF-16 following Windows/Wine's character walk over `.\` and `\..`.
// Wine: dlls/kernelbase/path.c PathCanonicalizeW
fn canonicalize_w(src: &[u16]) -> Option<Vec<u16>> {
    if src.len() >= MAX_PATH {
        return None;
    }
    if src.is_empty() {
        return Some(vec![b'\\' as u16]);
    }
    let bs = b'\\' as u16;
    let dot = b'.' as u16;
    let colon = b':' as u16;

    let mut buf = vec![0u16; MAX_PATH + 2];
    let mut dst = 0usize;
    let mut i = 0usize;

    // Copy path root.
    if src.first() == Some(&bs) {
        if let Some(slot) = buf.get_mut(dst) {
            *slot = bs;
        }
        dst = dst.saturating_add(1);
        i = 1;
    } else if src.len() >= 2 && src.get(1) == Some(&colon) {
        for &c in src.get(..2).unwrap_or(&[]) {
            if let Some(slot) = buf.get_mut(dst) {
                *slot = c;
            }
            dst = dst.saturating_add(1);
        }
        i = 2;
        if src.get(2) == Some(&bs) {
            if let Some(slot) = buf.get_mut(dst) {
                *slot = bs;
            }
            dst = dst.saturating_add(1);
            i = 3;
        }
    }

    while let Some(&c) = src.get(i) {
        if c == dot {
            if src.get(i.saturating_add(1)) == Some(&bs)
                && (i == 0
                    || src.get(i.saturating_sub(1)) == Some(&bs)
                    || src.get(i.saturating_sub(1)) == Some(&colon))
            {
                // Skip `.\`.
                i = i.saturating_add(2);
                continue;
            }
            if src.get(i.saturating_add(1)) == Some(&dot)
                && dst > 0
                && buf.get(dst.saturating_sub(1)) == Some(&bs)
            {
                if let Some(slot) = buf.get_mut(dst) {
                    *slot = 0;
                }
                if dst > 1
                    && buf.get(dst.saturating_sub(1)) == Some(&bs)
                    && (buf.get(dst.saturating_sub(2)) != Some(&bs) || dst > 2)
                {
                    if buf.get(dst.saturating_sub(2)) == Some(&colon)
                        && (dst > 3 || buf.get(dst.saturating_sub(3)) == Some(&colon))
                    {
                        dst = dst.saturating_sub(2);
                        while dst > 0 && buf.get(dst) != Some(&bs) {
                            dst = dst.saturating_sub(1);
                        }
                        if buf.get(dst) == Some(&bs) {
                            dst = dst.saturating_add(1);
                        } else {
                            dst = 0;
                        }
                    } else if buf.get(dst.saturating_sub(2)) != Some(&colon)
                        && !is_unc_server_share_w(buf.get(..dst).unwrap_or(&[]))
                    {
                        dst = dst.saturating_sub(2);
                    }
                }
                while dst > 0 && buf.get(dst) != Some(&bs) {
                    dst = dst.saturating_sub(1);
                }
                if dst == 0 {
                    if let Some(slot) = buf.get_mut(dst) {
                        *slot = bs;
                    }
                    dst = 1;
                    i = i.saturating_add(1);
                }
                i = i.saturating_add(2).min(src.len());
                continue;
            }
        }
        if dst >= MAX_PATH {
            return None;
        }
        if let Some(slot) = buf.get_mut(dst) {
            *slot = c;
        }
        dst = dst.saturating_add(1);
        i = i.saturating_add(1);
    }

    // Append '\' to naked drive specs (e.g. "C:" -> "C:\").
    if dst == 2 && buf.get(1) == Some(&colon) {
        if let Some(slot) = buf.get_mut(dst) {
            *slot = bs;
        }
        dst = 3;
    }
    if dst >= MAX_PATH {
        return None;
    }
    Some(buf.get(..dst).unwrap_or(&[]).to_vec())
}

// Wine: dlls/kernelbase/path.c PathCombineW
fn combine_w(dir: Option<&[u16]>, file: Option<&[u16]>) -> Option<Vec<u16>> {
    if dir.is_none() && file.is_none() {
        return None;
    }
    if dir.is_some_and(|d| d.len() >= MAX_PATH) || file.is_some_and(|f| f.len() >= MAX_PATH) {
        return None;
    }
    let bs = b'\\' as u16;
    let mut use_both = false;
    let mut strip = false;
    let mut tmp: Vec<u16> = Vec::new();
    let mut file_slice: &[u16] = file.unwrap_or(&[]);

    if file.is_none_or(<[u16]>::is_empty)
        && let Some(d) = dir
    {
        tmp.extend_from_slice(d);
    } else if dir.is_none_or(<[u16]>::is_empty) || !is_relative_w(file_slice) {
        if dir.is_none_or(<[u16]>::is_empty)
            || file_slice.first() != Some(&bs)
            || is_unc_w(file_slice)
        {
            tmp.extend_from_slice(file_slice);
        } else {
            use_both = true;
            strip = true;
        }
    } else {
        use_both = true;
    }

    if use_both {
        if let Some(d) = dir {
            tmp.extend_from_slice(d);
        }
        if strip {
            strip_to_root_vec(&mut tmp);
            file_slice = file_slice.get(1..).unwrap_or(&[]);
        }
        if tmp.len() >= MAX_PATH {
            return None;
        }
        if !tmp.is_empty() && tmp.last() != Some(&bs) {
            if tmp.len().saturating_add(1) >= MAX_PATH {
                return None;
            }
            tmp.push(bs);
        }
        if tmp.len().saturating_add(file_slice.len()) >= MAX_PATH {
            return None;
        }
        tmp.extend_from_slice(file_slice);
    }

    canonicalize_w(&tmp)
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
    let Some(mut s) = read_w(ctx, pszPath) else {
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
    let Some(s) = read_a(ctx, pszPath) else {
        return true;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    is_relative_w(&w)
}

/// PathIsRelativeW: TRUE if UTF-16 path is NULL, empty, or has no root.
// Wine: dlls/kernelbase/path.c PathIsRelativeW
#[win32_derive::dllexport]
pub fn PathIsRelativeW(ctx: &mut Context, pszPath: u32) -> bool {
    let Some(w) = read_w(ctx, pszPath) else {
        return true;
    };
    is_relative_w(&w)
}

/// PathSkipRootA: returns pointer past `X:\` or `\\server\share\`, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootA
#[win32_derive::dllexport]
pub fn PathSkipRootA(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(s) = read_a(ctx, pszPath) else {
        return 0;
    };
    let w: Vec<u16> = s.into_iter().map(u16::from).collect();
    skip_root_w(&w).map_or(0, |r| pszPath.wrapping_add(r as u32))
}

/// PathSkipRootW: returns pointer past `X:\` or `\\server\share\`, or NULL if none.
// Wine: dlls/kernelbase/path.c PathSkipRootW
#[win32_derive::dllexport]
pub fn PathSkipRootW(ctx: &mut Context, pszPath: u32) -> u32 {
    let Some(w) = read_w(ctx, pszPath) else {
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
        if let Some(s) = read_a(ctx, fname) {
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
        if let Some(s) = read_w(ctx, fname) {
            let _ = write_w(ctx, "PathStripPathW", pszPath, &s);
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
    let Some(mut s) = read_w(ctx, pszPath) else {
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
    let Some(s) = read_a(ctx, pszPath) else {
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
    let Some(w) = read_w(ctx, pszPath) else {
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
    let d = read_w(ctx, pszDir);
    let f = read_w(ctx, pszFile);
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
