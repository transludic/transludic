//! InternetCanonicalizeUrlW against a run of Wine 12.0-rc1 (wininet.dll, builtin).
//!
//! `canon_probe.wine.txt` is the output of the probes tools/wineprobe/wininet_canon.c to
//! wininet_canon5.c (same harness, more inputs each), run by tools/wine_probe.py: one line per input and
//! flag set, `C <flags>`, a tab, the input, a tab, `1`, a tab,
//! `len=<characters written>`, a tab, the output (every character above U+007F shown as `?`); a call that
//! failed has `0` and its error instead. The inputs go beyond the examples of the review: each rule is
//! tried on several neighbouring inputs and under every flag set that changes it.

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
/// only spaces succeeds with length 0 (REVIEW1 finding 18).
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
