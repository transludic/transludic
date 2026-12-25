// SPDX-License-Identifier: LGPL-2.1-or-later
//! FindFirstFile's wildcard match against a name's short (8.3) form: Windows lists an entry
//! whose long name a pattern misses when its short name matches ("*." finds ".a", whose short
//! name has no extension; "*.htm" finds "page.html"). Wine does it in NtQueryDirectoryFile
//! (dlls/ntdll/unix/file.c append_entry): the long name first, then, for a name that isn't a
//! legal 8.3 name, the one hash_short_file_name gives it.
//!
//! The short name matched is Wine's hashed form ("A~~~~GPU" for ".a"), not the "~N" name
//! cAlternateFileName and GetShortPathName report (shortname.rs, Microsoft's documented rule):
//! the "~N" form of a one-letter base ("A~1", three characters) would match "???." and ">>>.",
//! which Windows' results exclude (kernel32 tests file.c test_FindFirstFile_wildcards), while
//! Wine's form gives Windows' list for every pattern of that table. The two names differing is
//! logged (faked!, kind differs) when a match comes only through the short form.
//!
//! Ported from Wine and kept here so it can be replaced as a unit. Copyright the Wine project
//! authors; LGPL-2.1-or-later.
// provenance: wine-port dlls/ntdll/unix/file.c hash_short_file_name, is_legal_8dot3_name,
// append_entry (LGPL-2.1-or-later)

/// Wine's INVALID_DOS_CHARS with '~', '.', and any char > 0x7f
/// (dlls/ntdll/unix/file.c is_invalid_dos_char).
fn is_invalid_dos_char(c: u16) -> bool {
    if c > 0x7f {
        return true;
    }
    const INVALID: &[u16] = &[
        b'*' as u16,
        b'?' as u16,
        b'<' as u16,
        b'>' as u16,
        b'|' as u16,
        b'"' as u16,
        b'+' as u16,
        b'=' as u16,
        b',' as u16,
        b';' as u16,
        b'[' as u16,
        b']' as u16,
        b' ' as u16,
        0xe5,
        b'~' as u16,
        b'.' as u16,
    ];
    INVALID.contains(&c)
}

/// towlower on one UTF-16 unit: a unit that isn't a character by itself (a surrogate), or
/// whose lowercase isn't one unit, stays as it is.
fn lower(c: u16) -> u16 {
    let Some(ch) = char::from_u32(u32::from(c)) else {
        return c;
    };
    let mut l = ch.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) if (x as u32) <= 0xffff => x as u32 as u16,
        _ => c,
    }
}

/// Wine's simplified RtlIsNameLegalDOS8Dot3: at most 8 characters, a dot and at most 3 more,
/// nothing outside ASCII or in INVALID_DOS_CHARS (with ':', '/' and '\'), no leading dot
/// except "." and "..".
// Wine: dlls/ntdll/unix/file.c is_legal_8dot3_name
fn is_legal_8dot3_name(name: &[u16]) -> bool {
    const INVALID: &[u8] = b"*?<>|\"+=,;[] :/\\";
    let len = name.len();
    if len > 12 {
        return false;
    }
    if name.first() == Some(&(b'.' as u16)) {
        return len == 1 || (len == 2 && name.get(1) == Some(&(b'.' as u16)));
    }
    let mut dot: Option<usize> = None;
    for (i, &c) in name.iter().enumerate() {
        if c > 0x7f || c == 0xe5 || INVALID.iter().any(|&b| u16::from(b) == c) {
            return false;
        }
        if c == b'.' as u16 {
            if dot.is_some() {
                return false;
            }
            dot = Some(i);
        }
    }
    match dot {
        None => len <= 8,
        Some(d) => d <= 8 && matches!(len.checked_sub(d), Some(2..=4)),
    }
}

/// The hashed 8.3 name Wine gives a name that isn't a legal 8.3 one: its first four kept
/// characters ('_' for one DOS names forbid), '~' up to five, three characters of a hash of
/// the whole name, then a dot and the first three of the extension; uppercased as append_entry
/// stores it. Names are compared case-insensitively (Wine's !is_case_sensitive hash).
// Wine: dlls/ntdll/unix/file.c hash_short_file_name (and append_entry's wcsupr)
fn hash_short_file_name(name: &[u16]) -> Vec<u16> {
    const HASH_CHARS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ012345";
    let mut hash: u16 = 0xbeef;
    for w in name.windows(2) {
        if let [a, b] = *w {
            hash = (hash << 3) ^ (hash >> 5) ^ lower(a) ^ (lower(b) << 8);
        }
    }
    if let Some(&last) = name.last() {
        hash = (hash << 3) ^ (hash >> 5) ^ lower(last);
    }
    // The last dot (not counting leading dots, nor one that is the last character) starts the
    // extension.
    let lead = name.iter().take_while(|&&c| c == b'.' as u16).count();
    let end = name.len();
    let ext = (lead.saturating_add(1)..end.saturating_sub(1))
        .filter(|&i| name.get(i) == Some(&(b'.' as u16)))
        .last();
    let dos = |c: u16| {
        if is_invalid_dos_char(c) {
            b'_' as u16
        } else {
            c
        }
    };
    let mut out: Vec<u16> = Vec::with_capacity(12);
    let mut left = 4i32;
    for (i, &c) in name.iter().enumerate() {
        if left == 0 || Some(i) == ext {
            break;
        }
        if c == b'.' as u16 {
            continue;
        }
        out.push(dos(c));
        left = left.saturating_sub(1);
    }
    // "while (i-- >= 0)": one '~' more than the characters left.
    for _ in 0..=left {
        out.push(b'~' as u16);
    }
    for shift in [10u16, 5, 0] {
        let k = usize::from((hash >> shift) & 0x1f);
        out.push(u16::from(HASH_CHARS.get(k).copied().unwrap_or(b'_')));
    }
    if let Some(e) = ext {
        out.push(b'.' as u16);
        out.extend(
            name.iter()
                .skip(e.saturating_add(1))
                .take(3)
                .map(|&c| dos(c)),
        );
    }
    String::from_utf16_lossy(&out)
        .to_uppercase()
        .encode_utf16()
        .collect()
}

/// The short name Wine's directory listing matches `name` by: None for a legal 8.3 name
/// (it has none; "." and ".." included).
pub(crate) fn wine_short_name(name: &str) -> Option<String> {
    let w: Vec<u16> = name.encode_utf16().collect();
    if w.is_empty() || is_legal_8dot3_name(&w) {
        return None;
    }
    Some(String::from_utf16_lossy(&hash_short_file_name(&w)))
}

/// Whether `pattern` (a FindFirstFile pattern) matches `name` only through its short name.
// Wine: dlls/ntdll/unix/file.c append_entry: `if (mask && !match_filename(long)) { if
// (!short_len) skip; if (!match_filename(short)) skip; }`
pub(crate) fn matches_short(pattern: &str, name: &str, long_matches: bool) -> bool {
    if long_matches {
        return false;
    }
    let Some(short) = wine_short_name(name) else {
        return false;
    };
    let hit = super::file::dos_match(pattern, &short);
    if hit {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "FindFirstFile: a wildcard matches a name by Wine's hashed short name (A~~~~XYZ), not the ~N name cAlternateFileName reports"
        );
    }
    hit
}
