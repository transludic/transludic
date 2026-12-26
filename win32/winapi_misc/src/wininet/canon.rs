//! The two stages of `InternetCanonicalizeUrl`: structural canonicalization of the URL text, then
//! escaping of unsafe characters.
//!
//! Written from the rows of Wine's test tables (dlls/shlwapi/tests/url.c, dlls/wininet/tests/url.c and
//! internet.c; kept in tests_canon_rows.rs) and from runs of the probes tools/wineprobe/wininet_canon*.c
//! under Wine 12.0-rc1, whose output (canon_probe.wine.txt, about 7000 rows) tests_canon_probe.rs replays.
//! No documentation page was read for it.
//!
//! A URL is split into scheme, authority, path and extra information (query and fragment). What each step
//! does depends on the kind of scheme, which `SCHEMES` and the `Rules` constants record as data:
//!  - network schemes (http, ftp, ...): authority and path, dot segments go unless the path starts with one;
//!  - opaque schemes (mailto, javascript, ...): nothing is rewritten;
//!  - file: and DOS/UNC paths: rewritten to the form `InternetCanonicalizeUrl` returns with
//!    URL_WININET_COMPATIBILITY, `file://C:\dir\x` and `file://\\host\share\x`;
//!  - mk:, any unknown scheme and no scheme: each with its own rules.

use super::url::{eq_ascii_ci, is_drive_spec, is_scheme_char, to_ascii_lower};

const SLASH: u16 = b'/' as u16;
const BSLASH: u16 = b'\\' as u16;
const QMARK: u16 = b'?' as u16;
const HASH: u16 = b'#' as u16;
const DOT: u16 = b'.' as u16;
const SPACE: u16 = b' ' as u16;
const PERCENT: u16 = b'%' as u16;
const AT: u16 = b'@' as u16;

/// How a scheme's URLs are rewritten.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Authority and path; `\` is turned into `/`.
    NetSlash,
    /// Authority and path; `\` stays but separates segments.
    NetKeep,
    /// Nothing after the colon is rewritten.
    Opaque,
    File,
    Mk,
}

/// Schemes the canonicalizer knows by name (UrlCanonicalize's list); any other scheme is "unknown".
// Wine: dlls/shlwapi/tests/url.c test_UrlCanonicalizeA: the prefixes of the http_tests, opaque_tests and mk rows.
const SCHEMES: &[(&[u8], Kind)] = &[
    (b"ftp", Kind::NetKeep),
    (b"gopher", Kind::NetSlash),
    (b"http", Kind::NetSlash),
    (b"https", Kind::NetSlash),
    (b"local", Kind::NetKeep),
    (b"news", Kind::NetSlash),
    (b"nntp", Kind::NetSlash),
    (b"res", Kind::NetKeep),
    (b"snews", Kind::NetSlash),
    (b"telnet", Kind::NetSlash),
    (b"wais", Kind::NetKeep),
    (b"about", Kind::Opaque),
    (b"javascript", Kind::Opaque),
    (b"mailto", Kind::Opaque),
    (b"shell", Kind::Opaque),
    (b"vbscript", Kind::Opaque),
    (b"file", Kind::File),
    (b"mk", Kind::Mk),
];

fn scheme_kind(name: &[u16]) -> Option<Kind> {
    SCHEMES
        .iter()
        .find(|(n, _)| eq_ascii_ci(name, n))
        .map(|&(_, k)| k)
}

fn sub(s: &[u16], start: usize, end: usize) -> &[u16] {
    s.get(start..end).unwrap_or(&[])
}

fn from(s: &[u16], at: usize) -> &[u16] {
    s.get(at..).unwrap_or(&[])
}

fn is_sep(c: u16) -> bool {
    c == SLASH || c == BSLASH
}

fn find(s: &[u16], pred: impl Fn(u16) -> bool) -> usize {
    s.iter().position(|&c| pred(c)).unwrap_or(s.len())
}

fn next(i: usize) -> usize {
    i.saturating_add(1)
}

/// Splits `scheme:rest` when the text before the first colon is a scheme.
fn split_scheme(s: &[u16]) -> Option<(&[u16], &[u16])> {
    let colon = s.iter().position(|&c| c == b':' as u16)?;
    let scheme = sub(s, 0, colon);
    // One character before the colon is not a scheme (`1:foo` stays as it is); a drive letter is handled
    // before this is asked.
    if scheme.len() < 2 || !scheme.iter().all(|&c| is_scheme_char(c)) {
        return None;
    }
    Some((scheme, from(s, next(colon))))
}

fn push_str(out: &mut Vec<u16>, s: &str) {
    out.extend(s.encode_utf16());
}

/// Leading and trailing characters up to U+0020 are dropped, tab, CR and LF are removed everywhere.
// Wine: dlls/shlwapi/tests/url.c test_UrlCanonicalizeA, the row with control characters around "wine://./..".
fn clean(url: &[u16]) -> Vec<u16> {
    let start = find(url, |c| c > 0x20);
    let end = url
        .iter()
        .rposition(|&c| c > 0x20)
        .map_or(start, |p| next(p));
    sub(url, start, end)
        .iter()
        .copied()
        .filter(|&c| !matches!(c, 9 | 10 | 13))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Dot segments
// ---------------------------------------------------------------------------------------------

/// What differs between scheme kinds when a URL is taken apart and put together.
#[derive(Clone, Copy)]
struct Rules {
    /// `\` before the extra information becomes `/`.
    backslash_to_slash: bool,
    /// `\` ends a segment.
    seg_backslash: bool,
    /// A dot segment may end with `\`.
    dot_backslash: bool,
    /// `..` that has nothing to remove stays (and an emptied path becomes `/`); else it is dropped.
    keep_excess_dots: bool,
    /// `/\`, `\/` and `\\` open an authority, not only `//`.
    auth_backslash: bool,
    /// With an authority, a path whose first segment is a dot segment is left as it is.
    leave_leading_dots: bool,
    lower_host: bool,
    /// `#frag?query` becomes `?query#frag`.
    swap_fragment_query: bool,
    /// The authority ends at `?` and `#` too.
    host_ends_at_extra: bool,
    /// `//` opens an authority (mk: has none unless the text starts with `@`).
    has_authority: bool,
    /// A `\` right after a single leading `/` is dropped (`/\foo` is `/foo`).
    drop_root_backslash: bool,
}

const NET_SLASH: Rules = Rules {
    backslash_to_slash: true,
    seg_backslash: false,
    dot_backslash: false,
    keep_excess_dots: false,
    auth_backslash: true,
    leave_leading_dots: true,
    lower_host: true,
    swap_fragment_query: false,
    host_ends_at_extra: true,
    has_authority: true,
    drop_root_backslash: false,
};
const NET_KEEP: Rules = Rules {
    backslash_to_slash: false,
    seg_backslash: true,
    dot_backslash: true,
    keep_excess_dots: false,
    auth_backslash: true,
    leave_leading_dots: true,
    lower_host: true,
    swap_fragment_query: false,
    host_ends_at_extra: true,
    has_authority: true,
    drop_root_backslash: false,
};
const MK: Rules = Rules {
    backslash_to_slash: false,
    seg_backslash: true,
    dot_backslash: false,
    keep_excess_dots: false,
    auth_backslash: false,
    leave_leading_dots: true,
    lower_host: false,
    swap_fragment_query: false,
    host_ends_at_extra: false,
    has_authority: false,
    drop_root_backslash: false,
};
const GENERIC: Rules = Rules {
    backslash_to_slash: false,
    seg_backslash: false,
    dot_backslash: false,
    keep_excess_dots: true,
    auth_backslash: false,
    leave_leading_dots: false,
    lower_host: false,
    swap_fragment_query: true,
    host_ends_at_extra: true,
    has_authority: true,
    drop_root_backslash: true,
};

/// A segment with the separator that follows it (none for the last segment).
#[derive(Clone, Copy)]
struct Seg<'a> {
    text: &'a [u16],
    sep: Option<u16>,
    /// A `..` that could not remove anything and was kept.
    kept_dotdot: bool,
}

fn segments(path: &[u16], seg_backslash: bool) -> Vec<Seg<'_>> {
    let mut segs = Vec::new();
    let mut start = 0;
    for (i, &c) in path.iter().enumerate() {
        if c == SLASH || (seg_backslash && c == BSLASH) {
            segs.push(Seg {
                text: sub(path, start, i),
                sep: Some(c),
                kept_dotdot: false,
            });
            start = next(i);
        }
    }
    segs.push(Seg {
        text: from(path, start),
        sep: None,
        kept_dotdot: false,
    });
    segs
}

#[derive(PartialEq, Eq)]
enum Dot {
    No,
    One,
    Two,
}

fn dot_kind(seg: &Seg, dot_backslash: bool) -> Dot {
    let sep_ok = match seg.sep {
        None | Some(SLASH) => true,
        Some(BSLASH) => dot_backslash,
        Some(_) => false,
    };
    match (sep_ok, seg.text) {
        (true, [DOT]) => Dot::One,
        (true, [DOT, DOT]) => Dot::Two,
        _ => Dot::No,
    }
}

/// Removes `.` and `..` segments. `protect_root`: a leading empty segment (the root) cannot be removed
/// by `..`; `first_verbatim`: the first segment is a drive-relative name and is never a dot segment.
// Wine: dlls/shlwapi/tests/url.c, the "unk_scheme", "http" and "misc" rows for what is removed and kept.
fn simplify(path: &[u16], r: &Rules, protect_root: bool, first_verbatim: bool) -> Vec<u16> {
    let segs = segments(path, r.seg_backslash);
    let rooted = segs
        .first()
        .is_some_and(|s| s.text.is_empty() && s.sep.is_some());
    let protected = usize::from(first_verbatim || (protect_root && rooted));
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
    let mut any_dot = false;
    for (i, seg) in segs.iter().enumerate() {
        let kind = if first_verbatim && i == 0 {
            Dot::No
        } else {
            dot_kind(seg, r.dot_backslash)
        };
        match kind {
            Dot::No => out.push(*seg),
            Dot::One => any_dot = true,
            Dot::Two => {
                any_dot = true;
                let can_pop = out.len() > protected && out.last().is_some_and(|l| !l.kept_dotdot);
                if can_pop {
                    out.pop();
                } else if r.keep_excess_dots {
                    out.push(Seg {
                        kept_dotdot: true,
                        ..*seg
                    });
                }
            }
        }
    }
    let mut joined = Vec::with_capacity(path.len());
    for seg in &out {
        joined.extend_from_slice(seg.text);
        match seg.sep {
            Some(c) => joined.push(c),
            None if seg.kept_dotdot => joined.push(SLASH),
            None => {}
        }
    }
    if joined.is_empty() && any_dot && r.keep_excess_dots {
        joined.push(SLASH);
    }
    joined
}

fn ends_with_dot_segment(path: &[u16], r: &Rules) -> bool {
    segments(path, r.seg_backslash)
        .last()
        .is_some_and(|s| dot_kind(s, r.dot_backslash) != Dot::No)
}

fn starts_with_dot_segment(path: &[u16], r: &Rules) -> bool {
    segments(path, r.seg_backslash)
        .get(1)
        .is_some_and(|s| dot_kind(s, r.dot_backslash) != Dot::No)
}

/// `#fragment?query` becomes `?query#fragment`; anything else is unchanged.
// Wine: dlls/shlwapi/tests/url.c "//a/b#c?d" rows (UNK, MISC and FILE tables).
fn swap_fragment_query(tail: &mut Vec<u16>) {
    if tail.first() != Some(&HASH) {
        return;
    }
    let Some(q) = tail.iter().position(|&c| c == QMARK) else {
        return;
    };
    let mut swapped = Vec::with_capacity(tail.len());
    swapped.extend_from_slice(from(tail, q));
    swapped.extend_from_slice(sub(tail, 0, q));
    *tail = swapped;
}

/// Authority, path and extra information of a URL body (what follows `scheme:`), rewritten under `r`.
fn canonicalize_hierarchical(body: &[u16], r: &Rules, no_meta: bool, at_host: bool) -> Vec<u16> {
    let mut s = body.to_vec();
    if r.backslash_to_slash {
        let end = find(&s, |c| c == QMARK || c == HASH);
        for c in s.iter_mut().take(end) {
            if *c == BSLASH {
                *c = SLASH;
            }
        }
    }
    let opens_authority = |a: Option<&u16>, b: Option<&u16>| match (a, b) {
        _ if !r.has_authority => false,
        (Some(&x), Some(&y)) if r.auth_backslash => is_sep(x) && is_sep(y),
        (Some(&x), Some(&y)) => x == SLASH && y == SLASH,
        _ => false,
    };
    // Where the authority (marker and host) ends; None when the URL has no authority.
    let head_end = if at_host && s.first() == Some(&AT) {
        Some(find(&s, |c| c == SLASH))
    } else if opens_authority(s.first(), s.get(1)) {
        let host = from(&s, 2);
        let n = if r.host_ends_at_extra {
            find(host, |c| c == SLASH || c == QMARK || c == HASH)
        } else {
            find(host, |c| c == SLASH)
        };
        Some(n.saturating_add(2))
    } else {
        None
    };
    if r.drop_root_backslash
        && head_end.is_none()
        && s.first() == Some(&SLASH)
        && s.get(1) == Some(&BSLASH)
    {
        // Wine run: `/\foo` is `/foo`, `/\/./a` is `//a`.
        s.remove(1);
    }
    let head_len = head_end.unwrap_or(0);
    let mut out: Vec<u16> = sub(&s, 0, head_len).to_vec();
    if r.lower_host {
        for c in out.iter_mut().skip(2) {
            *c = to_ascii_lower(*c);
        }
    }
    let rest = from(&s, head_len);
    let path_len = find(rest, |c| c == QMARK || c == HASH);
    let mut path = sub(rest, 0, path_len).to_vec();
    let mut tail = from(rest, path_len).to_vec();
    if head_end.is_some() && path.is_empty() {
        path.push(SLASH);
    }
    let leave = head_end.is_some() && r.leave_leading_dots && starts_with_dot_segment(&path, r);
    if !no_meta && !leave {
        let protect_root = head_end.is_some() || r.keep_excess_dots;
        path = simplify(&path, r, protect_root, false);
    } else if no_meta && r.keep_excess_dots && ends_with_dot_segment(&path, r) {
        // Wine: dlls/shlwapi/tests/url.c, the 0x08000000 (URL_DONT_SIMPLIFY) rows: "//a/.." -> "//a/../".
        path.push(SLASH);
    }
    if r.swap_fragment_query {
        swap_fragment_query(&mut tail);
    }
    out.extend_from_slice(&path);
    out.extend_from_slice(&tail);
    out
}

// ---------------------------------------------------------------------------------------------
// file: URLs, drive paths and UNC paths, in the form WININET_COMPATIBILITY returns
// ---------------------------------------------------------------------------------------------

/// Where a file URL's path lives.
enum Root<'a> {
    /// `file:name`, no slash after the colon.
    Relative,
    /// A drive such as `C:` (or `C|`); the path follows it.
    Drive(&'a [u16]),
    /// The local machine: `file:///dir` or `file://localhost/dir`.
    Local,
    /// A network share on `host`.
    Unc(&'a [u16]),
}

fn is_localhost(host: &[u16]) -> bool {
    eq_ascii_ci(host, b"localhost")
}

/// The text after a leading run of separators is a drive when it starts `X:` or `X|`.
fn drive_prefix(s: &[u16]) -> Option<&[u16]> {
    if is_drive_spec(s) { s.get(..2) } else { None }
}

/// The `#` that starts the fragment of a file path: the last one directly after `.htm` or `.html`.
/// What follows it is not touched; any other `#` is an ordinary character of the path. Only a `#` at
/// `min_at` or later counts.
// Wine run (wininet_canon*.c): `a.html#x/../y` is kept, `a.xhtml#x/../y` and `a.txt#x/../y` lose the
// `..`; `a.html#x/../b.html#y` is `b.html#y`; `a.html#b.html#c?d` is `a.html#b.html?d#c`.
fn html_fragment_start(region: &[u16], min_at: usize) -> Option<usize> {
    let after_html = |hash: usize| {
        let name = sub(region, 0, hash);
        [&b".htm"[..], &b".html"[..]].iter().any(|ext| {
            name.len() >= ext.len()
                && eq_ascii_ci(from(name, name.len().saturating_sub(ext.len())), ext)
        })
    };
    region
        .iter()
        .enumerate()
        .filter(|&(i, &c)| i >= min_at && c == HASH && after_html(i))
        .map(|(i, _)| i)
        .next_back()
}

/// `file:` URLs, drive paths (`C:\x`) and UNC paths (`\\host\x`). `after_colon` is what follows `file:`,
/// or the whole text for the two path forms.
// Wine: dlls/shlwapi/tests/url.c file_tests rows with URL_WININET_COMPATIBILITY,
// dlls/wininet/tests/internet.c (file:///C:/Program%20Files... -> file://C:\Program Files\...);
// the rest of the rules are from Wine runs (canon_probe.wine.txt).
fn canonicalize_file(after_colon: &[u16], no_meta: bool) -> Vec<u16> {
    let seps = after_colon.iter().take_while(|&&c| is_sep(c)).count();
    let after = from(after_colon, seps);
    // Root and the path text that follows it.
    let (root, path): (Root, &[u16]) = match seps {
        0 => match drive_prefix(after) {
            Some(d) => (Root::Drive(d), from(after, 2)),
            None => (Root::Relative, after),
        },
        1 | 3 => local_root(after_colon),
        _ => {
            // Two separators open an authority; more of them fold into those two. The host ends at the
            // next separator or `?`, not at `#`.
            let host_len = find(after, |c| is_sep(c) || c == QMARK);
            let host = sub(after, 0, host_len);
            let after_host = from(after, host_len);
            if let Some(d) = drive_prefix(host) {
                // `file://c:foo/bar`: the host is a drive and the rest of it starts the path.
                (Root::Drive(d), from(after, 2))
            } else if host.is_empty() || is_localhost(host) {
                after_localhost(after_host)
            } else if let Some(d) = drive_after_one_separator(after_host) {
                // `file://server/c:/x`: a drive right after the host wins over the host.
                (Root::Drive(d), from(after_host, 3))
            } else {
                (Root::Unc(host), after_host)
            }
        }
    };
    let hash_in_host = matches!(&root, Root::Unc(h) if h.contains(&HASH));
    let path = rewrite_file_path(path, &root, no_meta, hash_in_host);
    let mut out = Vec::with_capacity(path.len().saturating_add(16));
    push_str(&mut out, "file:");
    match root {
        Root::Relative => {}
        Root::Drive(d) => {
            push_str(&mut out, "//");
            out.extend_from_slice(d);
        }
        Root::Local => push_str(&mut out, "//"),
        Root::Unc(host) => {
            push_str(&mut out, "//\\\\");
            out.extend_from_slice(host);
        }
    }
    out.extend_from_slice(&path);
    out
}

/// A path on the local machine, `text` starting at its separators: a drive may follow them, otherwise
/// they fold into one root separator.
fn local_root(text: &[u16]) -> (Root<'_>, &[u16]) {
    let lead = text.iter().take_while(|&&c| is_sep(c)).count();
    let stripped = from(text, lead);
    match drive_prefix(stripped) {
        Some(d) => (Root::Drive(d), from(stripped, 2)),
        None => (Root::Local, from(text, lead.saturating_sub(1))),
    }
}

/// The text after `file://localhost` (or after an empty host): up to two separators may precede a drive;
/// otherwise the first of two or more separators is used up and the rest stay.
// Wine run: `file://localhost//c:/x` is `c:\x`, `file://localhost///c:/x` is `\\c:\x`,
// `file://localhost//b` is `\b`, `file://localhost///b` is `\\b`.
fn after_localhost(after_host: &[u16]) -> (Root<'_>, &[u16]) {
    let lead = after_host.iter().take_while(|&&c| is_sep(c)).count();
    if lead <= 2
        && let Some(d) = drive_prefix(from(after_host, lead))
    {
        return (Root::Drive(d), from(after_host, lead.saturating_add(2)));
    }
    (Root::Local, from(after_host, usize::from(lead >= 2)))
}

/// `text` is one separator and then a drive (`/c:`): the drive.
fn drive_after_one_separator(text: &[u16]) -> Option<&[u16]> {
    if text.first().is_some_and(|&c| is_sep(c)) {
        drive_prefix(from(text, 1))
    } else {
        None
    }
}

fn rewrite_file_path(path: &[u16], root: &Root, no_meta: bool, hash_in_host: bool) -> Vec<u16> {
    // A drive-relative path ("C:dir") has no root: its first name is kept as it is.
    let drive_relative =
        matches!(root, Root::Drive(_)) && !path.first().is_some_and(|&c| is_sep(c));
    // After a .htm/.html file name, `#` starts a fragment that is not touched and moves behind the query.
    // In a drive-relative path ("C:x.html#y") the first name belongs to the drive and does not count.
    let first_sep = find(path, is_sep);
    let fragment_at = html_fragment_start(path, if drive_relative { first_sep } else { 0 });
    let (head, fragment) = match fragment_at {
        Some(h) => (sub(path, 0, h), from(path, h)),
        None => (path, &[][..]),
    };
    // The query (from the first `?`) is left alone, in the head and in the fragment.
    let query_at = find(head, |c| c == QMARK);
    let (region_src, head_query) = (sub(head, 0, query_at), from(head, query_at));
    let fragment_query_at = find(fragment, |c| c == QMARK);
    let (fragment_head, fragment_query) = (
        sub(fragment, 0, fragment_query_at),
        from(fragment, fragment_query_at),
    );
    let mut region: Vec<u16> = region_src
        .iter()
        .map(|&c| if c == BSLASH { SLASH } else { c })
        .collect();
    if !no_meta {
        region = simplify(&region, &FILE_RULES, true, drive_relative);
        if matches!(root, Root::Relative) && region == [SLASH] {
            // `file:a/..` and `file:.` are empty, not a root.
            region.clear();
        }
    } else if !(drive_relative && !region.iter().any(|&c| is_sep(c)))
        && ends_with_dot_segment(&region, &FILE_RULES)
    {
        // Wine run: with ICU_NO_META `file:///c:/a/..` is `file://c:\a\..\`.
        region.push(SLASH);
    }
    if region.is_empty() && matches!(root, Root::Local | Root::Unc(_)) {
        region.push(SLASH);
    }
    // `/` becomes `\` up to the first `#` (a `#` in the host leaves all of them alone).
    let hash = if hash_in_host {
        0
    } else {
        find(&region, |c| c == HASH)
    };
    for c in region.iter_mut().take(hash) {
        if *c == SLASH {
            *c = BSLASH;
        }
    }
    if drive_relative && let Some(c) = region.iter_mut().find(|c| is_sep(**c)) {
        // The first separator of a drive-relative path is converted even after a `#` in the first name.
        *c = BSLASH;
    }
    region.extend_from_slice(head_query);
    region.extend_from_slice(fragment_query);
    region.extend_from_slice(fragment_head);
    region
}

const FILE_RULES: Rules = Rules {
    backslash_to_slash: true,
    seg_backslash: false,
    dot_backslash: false,
    keep_excess_dots: true,
    auth_backslash: false,
    leave_leading_dots: false,
    lower_host: false,
    swap_fragment_query: false,
    host_ends_at_extra: true,
    has_authority: true,
    drop_root_backslash: false,
};

// ---------------------------------------------------------------------------------------------
// Entry point of stage 1
// ---------------------------------------------------------------------------------------------

/// Stage 1: the canonical form of `url` (UrlCanonicalize with URL_WININET_COMPATIBILITY).
/// `no_meta`: leave `.` and `..` segments alone (ICU_NO_META, URL_DONT_SIMPLIFY).
pub(super) fn canonicalize(url: &[u16], no_meta: bool) -> Vec<u16> {
    let text = clean(url);
    let is_unc = text.first() == Some(&BSLASH) && text.get(1) == Some(&BSLASH);
    let split = split_scheme(&text);
    if is_unc || is_drive_spec(&text) {
        return canonicalize_file(&text, no_meta);
    }
    let Some((scheme, rest)) = split else {
        return canonicalize_hierarchical(&text, &GENERIC, no_meta, false);
    };
    let body = match scheme_kind(scheme) {
        Some(Kind::File) => return canonicalize_file(rest, no_meta),
        Some(Kind::NetSlash) => canonicalize_hierarchical(rest, &NET_SLASH, no_meta, false),
        Some(Kind::NetKeep) => canonicalize_hierarchical(rest, &NET_KEEP, no_meta, false),
        Some(Kind::Mk) => canonicalize_hierarchical(rest, &MK, no_meta, true),
        Some(Kind::Opaque) => rest.to_vec(),
        None if rest.first() == Some(&SLASH) => {
            canonicalize_hierarchical(rest, &GENERIC, no_meta, false)
        }
        None => canonicalize_opaque_unknown(rest, no_meta),
    };
    let mut out: Vec<u16> = scheme.iter().map(|&c| to_ascii_lower(c)).collect();
    out.push(b':' as u16);
    out.extend(body);
    out
}

/// An unknown scheme whose text does not start with a slash is opaque: only a path that is a single dot
/// goes, and `#frag?query` is reordered.
// Wine: dlls/shlwapi/tests/url.c misc rows "wine:.", "wine:./", "wine:a/b/./../c", "wine:.#c?d".
fn canonicalize_opaque_unknown(rest: &[u16], no_meta: bool) -> Vec<u16> {
    let path_len = find(rest, |c| c == QMARK || c == HASH);
    let mut out = Vec::with_capacity(rest.len());
    if no_meta || sub(rest, 0, path_len) != [DOT] {
        out.extend_from_slice(sub(rest, 0, path_len));
    }
    let mut tail = from(rest, path_len).to_vec();
    swap_fragment_query(&mut tail);
    out.extend_from_slice(&tail);
    out
}

// ---------------------------------------------------------------------------------------------
// Stage 2: escaping
// ---------------------------------------------------------------------------------------------

/// What the escaping stage was asked for.
#[derive(Clone, Copy, Default)]
pub(super) struct EscapeFlags {
    /// ICU_ENCODE_SPACES_ONLY: only U+0020 is escaped.
    pub spaces_only: bool,
    /// ICU_ENCODE_PERCENT: `%` is escaped too.
    pub percent: bool,
}

/// Which characters of a URL body are escaped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// A path: `/` stays, `?` (and `#` unless it is part of the path) starts text that is left alone.
    Path,
    /// A path-less name: `/` and `\` are escaped as well; `?` and `#` start text left alone.
    Segment,
    /// Everything unsafe, `/ \ ? #` included, up to the end.
    All,
}

struct Body {
    mode: Mode,
    /// `\` turns into `/` rather than `%5C`.
    backslash_to_slash: bool,
    /// `#` belongs to the path and is escaped.
    hash_in_path: bool,
}

fn is_unsafe(c: u16, percent: bool) -> bool {
    if c == PERCENT {
        return percent;
    }
    c <= 0x20
        || (0x7f..=0xff).contains(&c)
        || (c < 0x80
            && matches!(
                c as u8,
                b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'[' | b']' | b'`' | b'&'
            ))
}

fn push_percent(out: &mut Vec<u16>, c: u16) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let b = (c & 0xff) as usize;
    out.push(PERCENT);
    for nibble in [b >> 4, b & 0x0f] {
        out.push(HEX.get(nibble).map_or(b'0', |&h| h) as u16);
    }
}

fn escape_body(out: &mut Vec<u16>, body: &[u16], b: &Body, f: EscapeFlags) {
    let mut extra = false;
    for &raw in body {
        if f.spaces_only {
            // Only spaces are escaped, and `\` becomes `/` anywhere in the text where it does at all.
            let c = if raw == BSLASH && b.backslash_to_slash {
                SLASH
            } else {
                raw
            };
            if c == SPACE {
                push_percent(out, c);
            } else {
                out.push(c);
            }
            continue;
        }
        if extra {
            out.push(raw);
            continue;
        }
        if b.mode != Mode::All && (raw == QMARK || (raw == HASH && !b.hash_in_path)) {
            extra = true;
            out.push(raw);
            continue;
        }
        let c = if raw == BSLASH && b.backslash_to_slash {
            SLASH
        } else {
            raw
        };
        let escape = match b.mode {
            Mode::Segment => c == SLASH || c == BSLASH,
            Mode::All => matches!(c, SLASH | BSLASH | QMARK | HASH),
            Mode::Path => c == HASH,
        } || is_unsafe(c, f.percent);
        if escape {
            push_percent(out, c);
        } else {
            out.push(c);
        }
    }
}

/// Stage 2: percent-escapes unsafe characters; which ones depend on the scheme.
// Wine: dlls/shlwapi/tests/url.c TEST_ESCAPE rows (UrlEscapeA), dlls/wininet/tests/url.c InternetCanonicalizeUrl_test.
pub(super) fn escape(url: &[u16], f: EscapeFlags) -> Vec<u16> {
    let mut out = Vec::with_capacity(url.len().saturating_mul(2));
    let split = split_scheme(url);
    let (prefix, body, kind) = match split {
        Some((scheme, rest)) => (sub(url, 0, next(scheme.len())), rest, scheme_kind(scheme)),
        None => (&[][..], url, None),
    };
    out.extend_from_slice(prefix);
    // Only http and https turn `\` into `/` here (gopher, news and the others did it in stage 1, in the
    // part before `?` and `#`, and keep a later `\`).
    let slashy = split
        .is_some_and(|(scheme, _)| eq_ascii_ci(scheme, b"http") || eq_ascii_ci(scheme, b"https"));
    let mailto = split.is_some_and(|(scheme, _)| eq_ascii_ci(scheme, b"mailto"));
    match kind {
        Some(Kind::File) => escape_file(&mut out, body, f),
        // mailto: alone escapes `/ \ ? #` as well; the other opaque schemes escape like any other.
        Some(Kind::Opaque) if mailto => escape_body(
            &mut out,
            body,
            &Body {
                mode: Mode::All,
                backslash_to_slash: false,
                hash_in_path: false,
            },
            f,
        ),
        _ => {
            let rooted = split.is_none()
                || body.first() == Some(&SLASH)
                || (slashy && body.first() == Some(&BSLASH));
            escape_body(
                &mut out,
                body,
                &Body {
                    mode: if rooted { Mode::Path } else { Mode::Segment },
                    backslash_to_slash: slashy,
                    hash_in_path: false,
                },
                f,
            );
        }
    }
    out
}

/// `file:` URLs: the separators after the colon are folded to `///` (local) or `//` (host), `localhost`
/// is dropped, `\` becomes `/` and `#` is escaped.
// Wine: dlls/shlwapi/tests/url.c TEST_ESCAPE "file:" rows.
fn escape_file(out: &mut Vec<u16>, body: &[u16], f: EscapeFlags) {
    let seps = body.iter().take_while(|&&c| is_sep(c)).count();
    let after = from(body, seps);
    let file_body = Body {
        mode: Mode::Path,
        backslash_to_slash: true,
        hash_in_path: true,
    };
    match seps {
        0 => escape_body(out, body, &file_body, f),
        1 | 3 => {
            push_str(out, "///");
            escape_body(out, after, &file_body, f);
        }
        2 => {
            let host_len = find(after, is_sep);
            if is_localhost(sub(after, 0, host_len)) {
                push_str(out, "//");
                escape_body(out, from(after, host_len), &file_body, f);
            } else {
                push_str(out, "//");
                escape_body(out, after, &file_body, f);
            }
        }
        _ => {
            push_str(out, "//");
            escape_body(out, after, &file_body, f);
        }
    }
}
