//! The cookie `expires=` date (cookie_date.rs) and its effect on the jar, against Wine.
//!
//! Sources: the table of accepted forms in Wine's dlls/wininet/tests/internet.c
//! (test_InternetTimeToSystemTime) and `cookie_dates_probe.wine.txt`, the output of the probes
//! tools/wineprobe/wininet_dates.c and wininet_dates3.c run under Wine 12.0-rc1 (tools/wine_probe.py).
//! Each probe line is one of
//!  - `T [text]  <ret>  y-m-d dowN h:m:s`: what InternetTimeToSystemTimeA made of `text` (a field it
//!    could not read keeps the time of the call);
//!  - `K [text]  set=<r>  get=<r> ...`: whether `A=B; expires=<text>` was still there to read at once;
//!  - `D <label>  [first] [second] ...  get=<r> ...`: cookie strings set in turn on one host, and what
//!    the read gave.

use super::cookie_date::parse;
use super::extra::{Expiry, expiry};
use super::tests_cookies::{NO_MORE_ITEMS, get, set};

const PROBE: &str = include_str!("cookie_dates_probe.wine.txt");

/// The time of the dates_probe3 run (2026-12-25 23:10:10 UTC), against which the rows near that day
/// were read.
const RUN_NOW: i64 = 1_798_240_210;

/// Wine's table: the text and the (year, month, day, hour, minute, second) it reads as; None for the row
/// whose date is not read.
const TABLE: &[(&str, Option<[i64; 6]>)] = &[
    (
        "Fri, 07 Jan 2005 12:06:35 GMT",
        Some([2005, 1, 7, 12, 6, 35]),
    ),
    (
        "Fri, 07 Jan 2005 12:06:35 UTC",
        Some([2005, 1, 7, 12, 6, 35]),
    ),
    (" fri, 7 jan 2005 12 06 35", Some([2005, 1, 7, 12, 6, 35])),
    ("Fri, 07-01-2005 12:06:35", Some([2005, 1, 7, 12, 6, 35])),
    ("5, 07-01-2005 12:06:35 GMT", Some([2005, 1, 7, 12, 6, 35])),
    ("5, 07-01-2005 12:06:35 UTC", Some([2005, 1, 7, 12, 6, 35])),
    ("5, 07-01-2005 12:06:35 GMT;", Some([2005, 1, 7, 12, 6, 35])),
    (
        "5, 07-01-2005 12:06:35 GMT123",
        Some([2005, 1, 7, 12, 6, 35]),
    ),
    ("2, 11 01 2022 11 13 05", Some([2022, 1, 11, 11, 13, 5])),
    ("2, 11-01-2022 11#13^05", Some([2022, 1, 11, 11, 13, 5])),
    ("2, 11*01/2022 11+13=05", Some([2022, 1, 11, 11, 13, 5])),
    ("2, 11-Jan-2022 11:13:05", Some([2022, 1, 11, 11, 13, 5])),
    ("Fr", None),
    ("Fri Jan 7 12:06:35 2005", Some([2005, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 2005 GMT", Some([2005, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 2005 UTC", Some([2005, 1, 7, 12, 6, 35])),
    ("Fri, 7-Jan-05 12:06:35 GMT", Some([2005, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 99 UTC", Some([1999, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 100 UTC", Some([100, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 1600 UTC", Some([1600, 1, 7, 12, 6, 35])),
    (
        "Fri Jan 7 12:06:35 30828 UTC",
        Some([30828, 1, 7, 12, 6, 35]),
    ),
    ("Fri Jan 7 12:06:35 79 UTC", Some([2079, 1, 7, 12, 6, 35])),
    ("Fri Jan 7 12:06:35 80 UTC", Some([1980, 1, 7, 12, 6, 35])),
];

#[test]
fn the_accepted_forms_of_wines_table_are_read() {
    let mut bad = Vec::new();
    for &(text, want) in TABLE {
        let got = parse(text).map(|d| [d.year, d.month, d.day, d.hour, d.minute, d.second]);
        if got != want {
            bad.push(format!("{text:?}: expected {want:?}, got {got:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The text of a probe line's `[...]` (a tab was printed as `\t`).
fn bracketed(line: &str) -> Option<(String, &str)> {
    let rest = line.get(3..)?;
    let end = rest.find("]\t")?;
    let text = rest.get(..end)?.replace("\\t", "\t");
    Some((text, rest.get(end + 2..)?))
}

/// Our attribute split ends a value at `;`; Wine's date reader runs on over one, so a row where text
/// after the `;` holds part of the date cannot be asked of our parser.
fn is_cut_by_semicolon(text: &str) -> bool {
    text.split_once(';')
        .is_some_and(|(_, rest)| rest.bytes().any(|b| b.is_ascii_digit()))
}

#[test]
fn expiry_agrees_with_wine_on_every_probe_row() {
    let mut rows = 0;
    let mut bad = Vec::new();
    for line in PROBE.lines().filter(|l| l.starts_with("K [")) {
        let Some((text, rest)) = bracketed(line) else {
            continue;
        };
        if is_cut_by_semicolon(&text) {
            continue;
        }
        rows += 1;
        let value = text.split(';').next().unwrap_or("");
        let wine_keeps = rest.contains("get=1");
        let ours = expiry(value, RUN_NOW);
        if (ours != Expiry::Expired) != wine_keeps {
            bad.push(format!(
                "{text:?}: Wine {}, ours {ours:?}",
                if wine_keeps {
                    "keeps the cookie"
                } else {
                    "drops it"
                }
            ));
        }
    }
    assert!(rows > 500, "only {rows} K rows were read");
    assert!(
        bad.is_empty(),
        "{} rows differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The year, month and day Wine made of each text that is a date to both of us (and the time, where the
/// text gives all three numbers of it).
#[test]
fn dates_are_read_to_the_same_fields_as_wine() {
    let mut rows = 0;
    let mut bad = Vec::new();
    for line in PROBE.lines().filter(|l| l.starts_with("T [")) {
        let Some((text, rest)) = bracketed(line) else {
            continue;
        };
        let Some(fields) = rest.split('\t').nth(1) else {
            continue;
        };
        let Some(ours) = parse(&text).filter(|d| d.seconds().is_some()) else {
            continue;
        };
        // "2039-1-7 dow5 12:6:35"
        let mut parts = fields.split(' ');
        let date: Vec<i64> = parts
            .next()
            .unwrap_or("")
            .split('-')
            .filter_map(|n| n.parse().ok())
            .collect();
        let time: Vec<i64> = parts
            .nth(1)
            .unwrap_or("")
            .split(':')
            .filter_map(|n| n.parse().ok())
            .collect();
        rows += 1;
        let mut want = date.clone();
        let mut have = vec![ours.year, ours.month, ours.day];
        // Wine fills a missing part of the time ("12:06:") from the clock; only a full time is compared.
        let full_time = text.rsplit_once(':').is_some_and(|(before, after)| {
            before.contains(':') && after.starts_with(|c: char| c.is_ascii_digit())
        });
        if full_time {
            want.extend(&time);
            have.extend([ours.hour, ours.minute, ours.second]);
        }
        if want != have {
            bad.push(format!("{text:?}: Wine {want:?}, ours {have:?}"));
        }
    }
    assert!(rows > 300, "only {rows} T rows were compared");
    assert!(
        bad.is_empty(),
        "{} rows differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The `D` scenarios: strings set in turn on a host of their own, then the read.
#[test]
fn the_jar_after_each_scenario_is_what_wine_gave() {
    let mut ctx = crate::test_util::context();
    let mut rows = 0;
    let mut bad = Vec::new();
    for (n, line) in PROBE.lines().filter(|l| l.starts_with("D ")).enumerate() {
        let Some((label, rest)) = line.get(2..).and_then(|l| l.split_once('\t')) else {
            continue;
        };
        let Some((sets, result)) = rest.split_once("]\t") else {
            continue;
        };
        let url = format!("http://scenario{n}.example/");
        for data in sets.trim_start_matches('[').split("] [") {
            assert!(set(&mut ctx, &url, data), "{label}: set {data:?}");
        }
        let got = get(&mut ctx, &url);
        let want: Result<String, u32> = match result.trim().split_once("get=1 '") {
            Some((_, kept)) => Ok(kept.trim_end_matches('\'').to_string()),
            None => Err(NO_MORE_ITEMS),
        };
        rows += 1;
        if got != want {
            bad.push(format!("{label} {sets:?}: Wine {want:?}, ours {got:?}"));
        }
    }
    assert!(rows >= 20, "only {rows} scenarios were read");
    assert!(
        bad.is_empty(),
        "{} scenarios differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
