//! shlwapi's wide path and string helpers Crysis imports: PathRemoveFileSpecW (its launcher
//! strips the file name from its own path at startup) and StrStrIW.
// provenance-default: wine-informed (behaviour from Wine's kernelbase path.c/string.c and their
// tests; the structure is this project's)

use runtime::Context;

/// The NUL-terminated UTF-16 string at `p` (without the NUL); None if it runs off guest memory.
fn read_w(ctx: &Context, p: u32) -> Option<Vec<u16>> {
    let mut out = Vec::new();
    let mut at = p;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let c = match b {
            [lo, hi] => u16::from_le_bytes([*lo, *hi]),
            _ => return None,
        };
        if c == 0 {
            return Some(out);
        }
        out.push(c);
        at = at.checked_add(2)?;
    }
}

const BACKSLASH: u16 = b'\\' as u16;

fn is_alpha(c: Option<&u16>) -> bool {
    c.is_some_and(|&c| c < 0x80 && (c as u8).is_ascii_alphabetic())
}

/// Wine's is_drive_spec: a letter and ':'.
fn is_drive_spec(s: &[u16]) -> bool {
    is_alpha(s.first()) && s.get(1) == Some(&(b':' as u16))
}

fn starts_with_ascii(s: &[u16], prefix: &[u8], ignore_case: bool) -> bool {
    s.len() >= prefix.len()
        && s.iter().zip(prefix).all(|(&c, &p)| {
            if ignore_case {
                c < 0x80 && (c as u8).eq_ignore_ascii_case(&p)
            } else {
                c == u16::from(p)
            }
        })
}

/// Wine's is_prefixed_disk: "\\?\" and a drive.
fn is_prefixed_disk(s: &[u16]) -> bool {
    starts_with_ascii(s, b"\\\\?\\", false) && s.get(4..).is_some_and(is_drive_spec)
}

/// Wine's is_prefixed_volume: "\\?\Volume" (any case) and a braced GUID,
/// "{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}".
fn is_prefixed_volume(s: &[u16]) -> bool {
    if !starts_with_ascii(s, b"\\\\?\\Volume", true) {
        return false;
    }
    let Some(guid) = s.get(10..48) else {
        return false;
    };
    guid.iter().enumerate().all(|(i, &c)| match i {
        0 => c == u16::from(b'{'),
        37 => c == u16::from(b'}'),
        9 | 14 | 19 | 24 => c == u16::from(b'-'),
        _ => c < 0x80 && (c as u8).is_ascii_hexdigit(),
    })
}

pub(super) fn remove_file_spec_pub(s: &[u16]) -> Option<usize> {
    remove_file_spec(s)
}

/// PathRemoveFileSpecW's cut: the index to write the NUL at, or None (FALSE, path unchanged).
// Wine: dlls/kernelbase/path.c PathRemoveFileSpecW (the root end, then the last '\\' after it;
// a doubled separator before that '\\' goes too; else the path is cut at the root's end)
fn remove_file_spec(s: &[u16]) -> Option<usize> {
    if s.is_empty() {
        return None;
    }
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let root_end = if is_prefixed_volume(s) {
        Some(48)
    } else if is_prefixed_disk(s) {
        Some(6)
    } else if is_drive_spec(s) {
        Some(2)
    } else {
        None
    };
    let root_end = match root_end {
        Some(r) => {
            if at(r) == BACKSLASH {
                r.saturating_add(1)
            } else {
                r
            }
        }
        None => {
            let mut r = 0;
            if at(r) == BACKSLASH {
                r = r.saturating_add(1);
            }
            if at(r.saturating_add(1)) != u16::from(b'?') {
                if at(r) == BACKSLASH {
                    r = r.saturating_add(1);
                }
                if r > 1 && s.get(r..).is_some_and(is_drive_spec) {
                    r = r.saturating_add(2);
                }
                if at(r) == BACKSLASH
                    && at(r.saturating_add(1)) != 0
                    && at(r.saturating_add(1)) != BACKSLASH
                {
                    r = r.saturating_add(1);
                }
            }
            r
        }
    };
    let last = s
        .get(root_end..)
        .and_then(|t| t.iter().rposition(|&c| c == BACKSLASH))
        .map(|i| i.saturating_add(root_end));
    if let Some(p) = last {
        if p != root_end {
            let q = p.saturating_sub(1);
            return Some(if at(q) == BACKSLASH { q } else { p });
        }
    }
    if at(root_end) == 0 {
        None
    } else {
        Some(root_end)
    }
}

/// PathRemoveFileSpecW: cut the last component (and its separator) off the path; FALSE when
/// nothing was removed (NULL, empty, or nothing past the root).
// Wine: dlls/kernelbase/path.c PathRemoveFileSpecW (expected values: Wine's
// dlls/kernelbase/tests/path.c test_path_manipulation remove_file column)
#[win32_derive::dllexport]
pub fn PathRemoveFileSpecW(ctx: &mut Context, pszPath: u32) -> bool {
    if pszPath == 0 {
        return false;
    }
    let Some(s) = read_w(ctx, pszPath) else {
        crate::guest::bad_pointer("PathRemoveFileSpecW", pszPath);
        return false;
    };
    let Some(cut) = remove_file_spec(&s) else {
        return false;
    };
    let at = u32::try_from(cut)
        .ok()
        .and_then(|c| c.checked_mul(2))
        .and_then(|o| pszPath.checked_add(o));
    match at {
        Some(a) => crate::guest::write_bytes(&mut ctx.memory, a, &[0, 0]),
        None => false,
    }
}

/// StrCmpNIW's equality for `n` units: CompareStringW(NORM_IGNORECASE) on the thread's locale.
fn equal_ignore_case(ctx: &mut Context, a: u32, b: u32, n: usize) -> bool {
    const NORM_IGNORECASE: u32 = 1;
    const CSTR_EQUAL: i32 = 2;
    let n = i32::try_from(n).unwrap_or(i32::MAX);
    // Wine: dlls/kernelbase/string.c StrCmpNIW (CompareStringW(GetThreadLocale(), ...)).
    let lcid = crate::kernel32::GetThreadLocale(ctx);
    crate::kernel32::CompareStringW(
        ctx,
        lcid,
        NORM_IGNORECASE,
        crate::Ptr::new(a),
        n,
        crate::Ptr::new(b),
        n,
    ) == CSTR_EQUAL
}

/// StrStrIW: the first place `lpSrch` occurs in `lpFirst`, case-insensitively; NULL for a NULL
/// or empty search string or no match.
// Wine: dlls/kernelbase/string.c StrStrIW (each position compared with StrCmpNIW, which is
// CompareStringW(GetThreadLocale(), NORM_IGNORECASE); expected values: Wine's
// dlls/shlwapi/tests/string.c test_StrStrIW)
#[win32_derive::dllexport]
pub fn StrStrIW(ctx: &mut Context, lpFirst: u32, lpSrch: u32) -> u32 {
    if lpFirst == 0 || lpSrch == 0 {
        return 0;
    }
    let Some(s) = read_w(ctx, lpFirst) else {
        crate::guest::bad_pointer("StrStrIW", lpFirst);
        return 0;
    };
    let Some(search) = read_w(ctx, lpSrch) else {
        crate::guest::bad_pointer("StrStrIW", lpSrch);
        return 0;
    };
    let len = search.len();
    if len == 0 {
        return 0;
    }
    let mut i = 0usize;
    while i.saturating_add(len) <= s.len() {
        let Some(at) = u32::try_from(i)
            .ok()
            .and_then(|i| i.checked_mul(2))
            .and_then(|o| lpFirst.checked_add(o))
        else {
            return 0;
        };
        if equal_ignore_case(ctx, at, lpSrch, len) {
            return at;
        }
        i = i.saturating_add(1);
    }
    0
}

#[cfg(test)]
#[path = "tests_wide.rs"]
mod tests;
