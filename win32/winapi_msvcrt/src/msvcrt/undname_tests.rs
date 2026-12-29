// provenance: clean (expected values are a Wine 12 run of deusex-web tools/wineprobe/msvcrt_undname.c)
//! msvcrt's C++ name undecorator (undname.rs, __unDName). Every expected value is a line that
//! deusex-web's tools/wineprobe/msvcrt_undname.c printed under Wine 12
//! (probes/msvcrt_undname.wine.txt): `<flags>|<mangled>|<result>` for
//! `__unDName(NULL, mangled, 0, malloc, free, flags)`, and `buf|...` lines for the buffer path.
//! Bytes outside 0x20..0x7e, and backslash, are written \xNN; a NULL result is \N.

use super::tests::{ctx, put};
use super::*;
use crate::test_util::in_own_process;

const PROBE: &str = include_str!("probes/msvcrt_undname.wine.txt");

/// Names on which we knowingly print something else than Wine (under some or all flags), each
/// with the reason; undname.rs's doc lists them too. Each must still differ on some line.
const KNOWN_DIFFERENCES: &[(&str, &str)] = &[
    // Wine's msvcrt aborts (the probe printed \C); we return the name.
    ("??_R", "msvcrt aborts"),
    // An `$M` (auto) template argument: msvcrt prints `H04::AutoT::m`; we don't undecorate it.
    ("?m@?$AutoT@$MH04@@QAEXXZ", "msvcrt misparses $M"),
    ("?m@?$AutoT@$MH04@@QEAAXXZ", "msvcrt misparses $M"),
    // `$$Z` and `$$$V` pack separators: msvcrt prints `struct Z::y x` and `struct $V::y x`; we
    // print `struct y<> x` as LLVM does.
    ("?x@@3U?$y@$$Z@@A", "msvcrt misparses $$Z"),
    ("?x@@3U?$y@$$$V@@A", "msvcrt misparses $$$V"),
    // Corrupted names msvcrt half-parses: `public:  & __thiscall C::operator/=(class C,...)` and
    // `Z::A6AXH::FnHolder::m`; we don't undecorate them.
    (
        "??_0C@@QAEA#V0@ABV0@@Z",
        "corrupted: msvcrt prints a partial parse",
    ),
    (
        "?m@?$FnHolder@$#A6AXH@Z@@QAEXXZ",
        "corrupted: msvcrt prints a partial parse",
    ),
    // A lambda's type descriptor under 0x2800: msvcrt prints `class se_lambda::`1'::`1'::...`;
    // we print the enclosing function.
    (
        "?AV<lambda_0>@?0??use_lambda@@YAHH@Z@",
        "msvcrt misprints the local scope",
    ),
];

fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'\\' && b.get(i + 1) == Some(&b'x') {
            if let Some(v) = s
                .get(i + 2..i + 4)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn escape(v: &[u8]) -> String {
    let mut s = String::new();
    for &c in v {
        if !(0x20..=0x7e).contains(&c) || c == b'\\' {
            s += &format!("\\x{c:02x}");
        } else {
            s.push(c as char);
        }
    }
    s
}

/// The probe's `flags|mangled|result` lines.
fn cases() -> Vec<(u32, &'static str, &'static str)> {
    PROBE
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("buf|"))
        .map(|l| {
            let mut it = l.splitn(3, '|');
            let f = it.next().unwrap();
            let m = it.next().unwrap();
            let r = it.next().unwrap();
            (u32::from_str_radix(f, 16).unwrap(), m, r)
        })
        .collect()
}

#[test]
fn probe_has_the_cases() {
    let c = cases();
    assert!(c.len() > 2000, "{} cases", c.len());
}

/// undname() against every line Wine printed.
#[test]
fn undname_matches_wine() {
    let mut bad = Vec::new();
    let mut matched = 0;
    let mut differing = std::collections::HashSet::new();
    for (flags, mangled, want) in cases() {
        let got = match undname::undname(&unescape(mangled), flags) {
            Some(v) => escape(&v),
            None => "\\N".to_string(),
        };
        let known = KNOWN_DIFFERENCES.iter().any(|&(m, _)| m == mangled);
        if got == want {
            matched += 1;
        } else if known {
            differing.insert(mangled);
        } else {
            bad.push(format!(
                "{flags:04x}|{mangled}\n  wine {want}\n  ours {got}"
            ));
        }
    }
    for (m, why) in KNOWN_DIFFERENCES {
        assert!(
            differing.contains(m),
            "{m} ({why}) is allowlisted but matches Wine on every line now"
        );
    }
    assert!(
        bad.is_empty(),
        "{} lines differ from Wine ({matched} match):\n{}",
        bad.len(),
        bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The buffer path: __unDName copies into the caller's buffer, at most buflen - 1 characters.
#[test]
fn undname_buffer_path() {
    in_own_process(concat!(module_path!(), "::undname_buffer_path"), || {
        let mut ctx = ctx();
        let cases: &[(&str, &str, i32, u32)] = &[
            ("fits 64", "?f_stdcall@@YGHHH@Z", 64, 0),
            ("trunc 8", "?f_stdcall@@YGHHH@Z", 8, 0),
            ("trunc 1", "?f_stdcall@@YGHHH@Z", 1, 0),
            ("trunc 2", "?f_stdcall@@YGHHH@Z", 2, 0),
            ("exact", "?f_stdcall@@YGHHH@Z", 29, 0),
            ("exact+1", "?f_stdcall@@YGHHH@Z", 30, 0),
            ("negative", "?f_stdcall@@YGHHH@Z", -1, 0),
            ("negative -5", "?pub@C@@QAEHH@Z", -5, 0),
            ("bad name trunc 4", "not_mangled", 4, 0),
            ("bad name fits", "not_mangled", 64, 0),
            ("flags trunc 6", "?pub@C@@QAEHH@Z", 6, 0x1000),
            ("typeinfo", "?AVC@@", 64, 0x2800),
        ];
        let (buf, name) = (0x2000u32, 0x3000u32);
        for &(label, mangled, buflen, flags) in cases {
            // The probe's buffer: 255 'Z's and a NUL.
            put(&mut ctx, buf, &[b'Z'; 255]);
            put(&mut ctx, name, mangled.as_bytes());
            let r = rtti::__unDName(&mut ctx, buf, name, buflen, 0, 0, flags);
            let mut got = Vec::new();
            for i in 0..256 {
                match ctx.memory.read::<u8>(buf + i) {
                    0 => break,
                    c => got.push(c),
                }
            }
            let ret = if r == buf {
                "buffer"
            } else if r != 0 {
                "other"
            } else {
                "NULL"
            };
            super::tests::wine_in(PROBE, &format!("buf|{label}|{ret}|{}", escape(&got)));
        }
    });
}
