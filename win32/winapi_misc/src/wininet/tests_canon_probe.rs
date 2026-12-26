//! InternetCanonicalizeUrlW against a run of Wine 12.0-rc1 (wininet.dll, builtin).
//!
//! `canon_probe.wine.txt` is the output of the probes tools/wineprobe/wininet_canon.c to
//! wininet_canon6.c (same harness, more inputs each), run by tools/wine_probe.py: one line per input and
//! flag set, `C <flags>`, a tab, the input, a tab, `1`, a tab,
//! `len=<characters written>`, a tab, the output (every character above U+007F shown as `?`); a call that
//! failed has `0` and its error instead. The inputs go beyond the ticket's examples: each rule is
//! tried on several neighbouring inputs, most of them under all of the flag sets named in the probe sources.

use super::tests_canon::canon_icu;
use super::*;

const PROBE: &str = include_str!("canon_probe.wine.txt");

/// One probe line: flags, input, and Wine's result (`None` for a failed call).
struct Row<'a> {
    flags: u32,
    input: &'a str,
    result: Option<(u32, &'a str)>,
}

fn parse(line: &str) -> Option<Row<'_>> {
    let rest = line.strip_prefix("C ")?;
    let flags = u32::from_str_radix(rest.get(..8)?, 16).ok()?;
    let rest = rest.get(9..)?;
    if let Some(at) = rest.rfind("\t1\tlen=") {
        let input = rest.get(..at)?;
        let tail = rest.get(at + "\t1\tlen=".len()..)?;
        let (len, out) = tail.split_once('\t')?;
        return Some(Row {
            flags,
            input,
            result: Some((len.parse().ok()?, out)),
        });
    }
    let at = rest.rfind("\t0\terr=")?;
    Some(Row {
        flags,
        input: rest.get(..at)?,
        result: None,
    })
}

/// Our output as the probe prints it: characters above U+007F as `?`.
fn narrow(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect()
}

/// Rows whose result differs from Wine's, with the reason; none should be needed.
const KNOWN_DIFFERENCES: &[(&str, u32)] = &[];

#[test]
fn canonicalize_matches_the_wine_run() {
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    let mut rows = 0;
    for line in PROBE.lines() {
        let Some(row) = parse(line) else { continue };
        // An empty URL leaves the buffer and the length alone: the `E` test below asks for that.
        if row.input.is_empty() {
            continue;
        }
        rows += 1;
        if KNOWN_DIFFERENCES.contains(&(row.input, row.flags)) {
            continue;
        }
        let got = canon_icu(&mut ctx, row.input, row.flags).map(|(s, n)| (n, narrow(&s)));
        let want = row.result.map(|(n, s)| (n, s.to_string()));
        if got != want {
            bad.push(format!(
                "{:08x} {:?}: wine {want:?}, ours {got:?}",
                row.flags, row.input
            ));
        }
    }
    assert!(rows > 3000, "only {rows} probe rows were read");
    assert!(
        bad.is_empty(),
        "{} of {rows} rows differ from Wine:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The `E` rows of the probe: an empty URL succeeds and leaves the length as it was (100); a URL of
/// only spaces succeeds with length 0 (ticket 3260).
#[test]
fn empty_and_blank_urls_match_the_wine_run() {
    use super::tests_canon::{LEN_PTR, OUT_BUF, URL_PTR, write_w};
    let mut ctx = crate::test_util::context();
    let mut seen = 0;
    for line in PROBE.lines() {
        let Some(rest) = line.strip_prefix("E ") else {
            continue;
        };
        let (name, fields) = rest.split_once('\t').unwrap_or((rest, ""));
        let url = match name {
            "empty" => "",
            "spaces" => "  ",
            other => panic!("unknown E row {other:?}"),
        };
        let want_len: u32 = fields
            .split_whitespace()
            .find_map(|f| f.strip_prefix("len="))
            .and_then(|n| n.parse().ok())
            .expect("len= field");
        let want_ret = fields.contains("ret=1");
        write_w(&mut ctx, URL_PTR, url);
        ctx.memory.write::<u32>(LEN_PTR, 100);
        let ret = InternetCanonicalizeUrlW(&mut ctx, URL_PTR, OUT_BUF, LEN_PTR, 0);
        assert_eq!(ret, want_ret, "{name}");
        assert_eq!(ctx.memory.read::<u32>(LEN_PTR), want_len, "{name}");
        seen += 1;
    }
    assert_eq!(seen, 2);
}

/// `empty_probe.wine.txt` (tools/wineprobe/wininet_empty.c): an empty URL, one of blanks and one of a tab, with
/// every flag set and caller lengths 100, 1, 16 and 0, the buffer first full of text. A length of 0 fails
/// with ERROR_INVALID_PARAMETER and leaves the buffer alone; otherwise the call succeeds, an empty URL leaves
/// the length as it was, blanks give length 0, and in both only the first character of the buffer is written (NUL).
#[test]
fn empty_urls_match_the_wine_run_for_every_flag_set_and_buffer() {
    use super::tests_canon::{LEN_PTR, OUT_BUF, URL_PTR, write_w};
    let mut ctx = crate::test_util::context();
    let field = |fields: &[&str], key: &str| -> u32 {
        let prefix = format!("{key}=");
        fields
            .iter()
            .find_map(|f| f.strip_prefix(prefix.as_str()))
            .unwrap_or_else(|| panic!("no {key} in {fields:?}"))
            .parse()
            .unwrap_or_else(|_| panic!("bad {key} in {fields:?}"))
    };
    let mut seen = 0;
    for line in include_str!("empty_probe.wine.txt").lines() {
        let Some(rest) = line.strip_prefix("X ") else {
            continue;
        };
        let fields: Vec<&str> = rest.split('\t').collect();
        let url = match fields.first().copied() {
            Some("empty") => "",
            Some("spaces") => "  ",
            Some("tab") => "\t",
            other => panic!("unknown X row {other:?}"),
        };
        let flags = u32::from_str_radix(
            fields
                .iter()
                .find_map(|f| f.strip_prefix("flags="))
                .expect("flags="),
            16,
        )
        .expect("hex flags");
        let (len_in, want_ret, want_len) = (
            field(&fields, "len_in"),
            field(&fields, "ret") == 1,
            field(&fields, "len"),
        );
        let (buf0, buf1) = (field_hex(&fields, "buf0"), field_hex(&fields, "buf1"));
        let what = format!("{url:?} flags {flags:#x} len {len_in}");
        write_w(&mut ctx, URL_PTR, url);
        write_w(&mut ctx, OUT_BUF, "garbage-garbage-garbage-garbage");
        ctx.memory.write::<u32>(LEN_PTR, len_in);
        crate::kernel32::set_last_error(0xdead_beef);
        let ret = InternetCanonicalizeUrlW(&mut ctx, URL_PTR, OUT_BUF, LEN_PTR, flags);
        assert_eq!(ret, want_ret, "{what}");
        assert_eq!(ctx.memory.read::<u32>(LEN_PTR), want_len, "{what}");
        assert_eq!(u32::from(ctx.memory.read::<u16>(OUT_BUF)), buf0, "{what}");
        assert_eq!(
            u32::from(ctx.memory.read::<u16>(OUT_BUF.saturating_add(2))),
            buf1,
            "{what}"
        );
        if !want_ret {
            assert_eq!(
                crate::kernel32::GetLastError(&mut ctx),
                field(&fields, "err"),
                "{what}"
            );
        }
        seen += 1;
    }
    assert_eq!(seen, 72);
}

fn field_hex(fields: &[&str], key: &str) -> u32 {
    let prefix = format!("{key}=");
    fields
        .iter()
        .find_map(|f| f.strip_prefix(prefix.as_str()))
        .and_then(|v| u32::from_str_radix(v, 16).ok())
        .unwrap_or_else(|| panic!("no {key} in {fields:?}"))
}
