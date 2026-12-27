// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/kernelbase/path.c PathCanonicalizeW, PathCombineW (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! `PathCanonicalizeW` and `PathCombineW` character walks ported from Wine's
//! `dlls/kernelbase/path.c`. Contained here so they can be replaced as a unit.

use super::path::{MAX_PATH, is_relative_w, is_unc_server_share_w, is_unc_w, strip_to_root_vec};

/// Canonicalize a path in UTF-16 following Wine's `PathCanonicalizeW` walk over `.\` and `\..`.
pub(super) fn canonicalize_w(src: &[u16]) -> Option<Vec<u16>> {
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

/// Combine directory and file paths in UTF-16 following Wine's `PathCombineW`.
pub(super) fn combine_w(dir: Option<&[u16]>, file: Option<&[u16]>) -> Option<Vec<u16>> {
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
