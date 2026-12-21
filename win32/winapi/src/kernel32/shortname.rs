//! 8.3 short names: the name GetShortPathName gives a component that isn't a legal 8.3 name
//! ("Long Directory" is LONGDI~1, "Long File test.path" LONGFI~1.PAT), and the reverse: a path
//! that names a file by its short name opens it (file.rs walk, FindFirstFile, GetLongPathName).
//!
//! The rule is NTFS's (Microsoft, "Naming Files, Paths, and Namespaces" and KB 142982, how
//! Windows generates 8.3 names): leading periods, spaces and all periods but the last dropped,
//! characters 8.3 names forbid (+ , ; = [ ] and anything outside ASCII) made '_', uppercased;
//! the first six characters, "~1", then the first three of the extension. A name taken in the
//! directory moves to ~2, ~3 and so on.
//!
//! NTFS stores each file's short name when the file is made; nothing is stored here, so names
//! that collide get their numbers in the directory's name order (the order FindFirstFile lists),
//! and a file made later that sorts first can take another's number (faked, kind differs). Past
//! ~4 NTFS switches to a hashed form; here the number keeps counting.
// provenance-default: clean (written from Microsoft's documented rule; Wine's ntdll
// hash_short_file_name hashes instead, so its names differ, and isn't used)

use std::collections::HashSet;

/// `c` in a short name: uppercased, '_' for one 8.3 names forbid, None for one dropped (space,
/// period).
fn short_char(c: char) -> Option<char> {
    match c {
        ' ' | '.' => None,
        c if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase()),
        c if "!#$%&'()-@^_`{}~".contains(c) => Some(c),
        _ => Some('_'),
    }
}

/// The basis of `long`'s short name (every kept character of its base: the name takes up to six)
/// and its extension (up to 3); None when nothing of the base is left (only spaces and periods).
fn basis(long: &str) -> Option<(String, String)> {
    let name = long.trim_start_matches('.');
    let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let base: String = base.chars().filter_map(short_char).collect();
    let ext: String = ext.chars().filter_map(short_char).take(3).collect();
    (!base.is_empty()).then_some((base, ext))
}

/// Each entry of a directory listing `names` that needs a short name, with it, in the order the
/// numbers are given (names sorted as find_entries lists them). "." and ".." have none; a legal
/// 8.3 name is its own short name and takes that name from the others.
fn table(names: &[&str]) -> Vec<(String, String)> {
    let mut sorted: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| *n != "." && *n != "..")
        .collect();
    sorted.sort_by_cached_key(|n| (n.to_ascii_uppercase(), *n));
    sorted.dedup();
    let mut taken: HashSet<String> = sorted
        .iter()
        .filter(|n| super::lfile::is_8dot3(n))
        .map(|n| n.to_ascii_uppercase())
        .collect();
    // Where each basis's numbering resumes. Names sharing a basis (its first six characters and
    // its extension) try the same candidates, and every number below the last one given is
    // taken, so the next starts after it: the same names, in linear time for a directory of
    // thousands that collide (find_entries numbers every listing that has a long name).
    let mut resume: std::collections::HashMap<(String, String), u32> = Default::default();
    let mut out = Vec::new();
    for long in sorted {
        if super::lfile::is_8dot3(long) {
            continue;
        }
        let Some((base, ext)) = basis(long) else {
            continue;
        };
        let key: (String, String) = (base.chars().take(6).collect(), ext.clone());
        let start = resume.get(&key).copied().unwrap_or(1);
        for n in start..1_000_000 {
            let tail = format!("~{n}");
            let keep = 8usize.saturating_sub(tail.len()).min(6);
            let head: String = base.chars().take(keep).collect();
            let cand = if ext.is_empty() {
                format!("{head}{tail}")
            } else {
                format!("{head}{tail}.{ext}")
            };
            if taken.insert(cand.clone()) {
                if n > 1 {
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "short names: colliding names are numbered in name order (NTFS keeps each file's from its creation; past ~4 it hashes)"
                    );
                }
                out.push((long.to_string(), cand));
                resume.insert(key, n.saturating_add(1));
                break;
            }
        }
    }
    out
}

/// The short names of a directory listing's entries that need one (long name to short name),
/// numbered once for the whole listing: find_entries fills cAlternateFileName from it, so
/// FindFirstFile, GetShortPathName (which takes cAlternateFileName, as Wine's does) and an open
/// by short name (`long_in_dir`) agree (issues 2508, 2509).
pub(crate) fn short_names(names: &[&str]) -> std::collections::HashMap<String, String> {
    table(names).into_iter().collect()
}

/// The short name of `long` in a directory whose entries are `names`, None when `long` needs
/// none (a legal 8.3 name: GetShortPathName keeps it as given). The callers take
/// `short_names`' table, numbered once per listing; this one is the tests'.
#[cfg(test)]
pub(crate) fn short_name(names: &[&str], long: &str) -> Option<String> {
    if super::lfile::is_8dot3(long) {
        return None;
    }
    table(names)
        .into_iter()
        .find(|(l, _)| l == long)
        .map(|(_, s)| s)
}

/// The entry of `names` whose short name is `short` (ignoring case), if `short` can be one: a
/// legal 8.3 name with a '~' (every generated name has one).
pub(crate) fn long_name(names: &[&str], short: &str) -> Option<String> {
    if !short.contains('~') || !super::lfile::is_8dot3(short) {
        return None;
    }
    table(names)
        .into_iter()
        .find(|(_, s)| s.eq_ignore_ascii_case(short))
        .map(|(l, _)| l)
}

/// The entry of the real directory `dir` whose short name is `comp`, for a component no entry's
/// long name matches (file.rs walk). The numbers come from the merged view's listing (the real
/// entries with THESEUS_OVERLAY's, whiteouts and the whiteout list left out: file.rs
/// merged_entries), the listing find_entries numbers, so a short name GetShortPathName or
/// FindFirstFile gave opens the file it was given for, an overlay-only one included; the entry
/// may then exist only in the overlay, where resolve_path's shadow finds it (issue 2508).
pub(crate) fn long_in_dir(dir: &std::path::Path, comp: &str) -> Option<String> {
    if !comp.contains('~') {
        return None;
    }
    let entries = super::file::merged_entries(dir);
    let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
    long_name(&names, comp)
}

/// FindFirstFile's pattern as a short name: the listed entry it names, if it is one. A pattern
/// with wildcards matches long names only here (faked: Windows matches short names too, so
/// "*.htm" finds "page.html" by PAGE~1.HTM).
pub(crate) fn long_for_pattern(pattern: &str, listing: &[host::fs::DirEntry]) -> Option<String> {
    if pattern.contains(['*', '?']) {
        if listing.iter().any(|e| !super::lfile::is_8dot3(&e.name)) {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "FindFirstFile: a wildcard pattern matches long names only, not short (8.3) ones"
            );
        }
        return None;
    }
    if !pattern.contains('~') {
        return None;
    }
    let names: Vec<&str> = listing.iter().map(|e| e.name.as_str()).collect();
    long_name(&names, pattern)
}
