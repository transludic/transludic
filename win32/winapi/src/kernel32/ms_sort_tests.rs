// SPDX-License-Identifier: Apache-2.0
// provenance-file: clean (expected values from Microsoft's NT4-2003 sorting weight table, the
// Windows 10 table's documented "Äpple" key, Microsoft's API documentation, and the recorded
// output of Wine 12 runs in testdata/comparestring.*)
//! Tests of ms_sort.rs. Each expected value cites where it comes from: "nt4 <line>" is a line of
//! Microsoft's nt4-2003.txt sorting weight table, "win10 <line>" one of win10.txt's header,
//! "UCODEREF" [MS-UCODEREF] 3.1.5.2, "docs" Microsoft's API documentation. The Wine 12 matrix
//! (comparestring.units/.wine, recorded by running Wine) is the fallback oracle, with every cell
//! where NT's table decides differently listed and explained in `NT_DIFFERS_FROM_WINE`.

use super::*;

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn key(s: &str, lcid: u32, flags: u32) -> Vec<u8> {
    get_windows_sort_key(&u(s), lcid, flags)
}

fn cmp(lcid: u32, flags: u32, a: &str, b: &str) -> Ordering {
    compare_lcid(lcid, flags, &u(a), &u(b))
}

const EN_US: u32 = 0x409;
use Ordering::{Equal, Greater, Less};

// ---- Microsoft-documented values.

/// win10 lines 18-25: the sort key of "Äpple" is 0e 02 0e 7e 0e 7e 0e 48 0e 21 01 13 01 12 01
/// 01 00. The NT weights agree: nt4 206 (Ä 14 2 19 18), 122 (p 14 126), 118 (l 14 72), 111 (e
/// 14 33).
#[test]
fn apple_sort_key() {
    assert_eq!(
        key("Äpple", EN_US, 0),
        [
            0x0e, 0x02, 0x0e, 0x7e, 0x0e, 0x7e, 0x0e, 0x48, 0x0e, 0x21, 0x01, 0x13, 0x01, 0x12,
            0x01, 0x01, 0x00
        ]
    );
}

/// UCODEREF 3.1.5.2.2 CompareSortKeys: bytewise, then the shorter key first.
#[test]
fn compare_sort_keys_bytewise() {
    assert_eq!(compare_sort_keys(&[1, 2], &[1, 3]), Less);
    assert_eq!(compare_sort_keys(&[1, 4], &[1, 3]), Greater);
    assert_eq!(compare_sort_keys(&[1, 2], &[1, 2]), Equal);
    assert_eq!(compare_sort_keys(&[1], &[1, 0]), Less);
    assert_eq!(compare_sort_keys(&[1, 0], &[1]), Greater);
}

/// The empty string: four separators and the terminator (UCODEREF 3.1.5.2.4).
#[test]
fn empty_key() {
    assert_eq!(key("", EN_US, 0), [1, 1, 1, 1, 0]);
}

// ---- Table-derived orderings and keys.

/// nt4 107 (a 14 2 2 2), 76 (B 14 9 2 18), 75 (A 14 2 2 18): the AW decides a < B, the CW
/// a < A, and NORM_IGNORECASE (CASE_UPPER_MASK 0xe7) makes a and A equal.
#[test]
fn case_and_alphabetic() {
    assert_eq!(cmp(EN_US, 0, "a", "B"), Less);
    assert_eq!(cmp(EN_US, NORM_IGNORECASE, "a", "B"), Less);
    assert_eq!(cmp(EN_US, 0, "a", "A"), Less);
    assert_eq!(cmp(EN_US, NORM_IGNORECASE, "a", "A"), Equal);
    assert_eq!(cmp(EN_US, LINGUISTIC_IGNORECASE, "a", "A"), Equal);
    // "A": UW 0e 02, no diacritic (2 is trimmed), case 0x12 (0x10 upper | 0x02).
    assert_eq!(key("A", EN_US, 0), [0x0e, 0x02, 1, 1, 0x12, 1, 1, 0]);
    // Ignoring case and width, the case section is left out entirely.
    assert_eq!(
        key("A", EN_US, NORM_IGNORECASE | NORM_IGNOREWIDTH),
        [0x0e, 0x02, 1, 1, 1, 1, 0]
    );
}

/// nt4 239 (é 14 33 14 2), 111 (e 14 33 2 2), 664 (U+0301 1 0 12 0: a nonspace mark whose DW
/// is added to the base's, 2 + 12 = 14): e < é, é == e + U+0301, and NORM_IGNORENONSPACE
/// drops the diacritic section.
#[test]
fn diacritics() {
    assert_eq!(cmp(EN_US, 0, "e", "é"), Less);
    assert_eq!(cmp(EN_US, 0, "é", "e\u{301}"), Equal);
    assert_eq!(key("é", EN_US, 0), [0x0e, 0x21, 1, 0x0e, 1, 1, 1, 0]);
    assert_eq!(cmp(EN_US, NORM_IGNORENONSPACE, "e", "é"), Equal);
    assert_eq!(cmp(EN_US, LINGUISTIC_IGNOREDIACRITIC, "e", "é"), Equal);
}

/// nt4 52133 (EXPANSION 0x00e6 -> a e) and 52132 (0x00df -> s s); neither has a DEFAULT row,
/// so GetCharacterWeights gives EXPANSION (UCODEREF 3.1.5.2.9). nt4 52157-52158: U+FB03 ffi
/// expands to f + U+FB01, which expands again (3.1.5.2.10).
#[test]
fn expansions() {
    assert_eq!(key("æ", EN_US, 0), key("ae", EN_US, 0));
    assert_eq!(key("ß", EN_US, 0), key("ss", EN_US, 0));
    assert_eq!(key("\u{fb03}", EN_US, 0), key("ffi", EN_US, 0));
}

/// German phone book (LCID 0x10407, nt4 53537-53543): ä is `2 4 0 0`, EXPANSION entry 4
/// (nt4 52133, 0x00e6 -> a e), so ä sorts as "ae" there and not in the default sort.
#[test]
fn german_phone_book() {
    assert_eq!(cmp(0x1_0407, 0, "ä", "ae"), Equal);
    assert_eq!(cmp(0x1_0407, 0, "Ö", "OE"), Equal);
    assert_eq!(cmp(EN_US, 0, "ä", "ae"), Less);
}

/// Word sort (UCODEREF 3.1.5.2.14 PUNCTUATION): the hyphen (nt4 55, 6 130 2 2) is stored as a
/// special weight, ((0x1fff - Length(UnicodeWeights)) << 2) | 0x8003 then SM and AW, after the
/// fifth separator (Open 1: the later punctuation sorts first, following Wine 12's behaviour
/// where the pseudocode is ambiguous; real Windows unverified); SORT_STRINGSORT stores it as a
/// symbol, in the Unicode weights.
#[test]
fn word_sort_and_string_sort() {
    // c 14 10, o 14 124, p 14 126 (nt4 109, 121, 122); the hyphen at position 2: 0xfff7.
    assert_eq!(
        key("co-op", EN_US, 0),
        [
            0x0e, 0x0a, 0x0e, 0x7c, 0x0e, 0x7c, 0x0e, 0x7e, 1, 1, 1, 1, 0xff, 0xf7, 0x06, 0x82, 0
        ]
    );
    assert_eq!(cmp(EN_US, 0, "co-op", "coop"), Greater);
    // comparestring.wine: ab- < a'b < a-b < -ab (apostrophe nt4 49, 6 128 2 2).
    assert_eq!(cmp(EN_US, 0, "ab-", "a'b"), Less);
    assert_eq!(cmp(EN_US, 0, "a'b", "a-b"), Less);
    assert_eq!(cmp(EN_US, 0, "a-b", "-ab"), Less);
    assert_eq!(cmp(EN_US, SORT_STRINGSORT, "co-op", "coop"), Less);
    assert_eq!(
        key("co-op", EN_US, SORT_STRINGSORT),
        [
            0x0e, 0x0a, 0x0e, 0x7c, 0x06, 0x82, 0x0e, 0x7c, 0x0e, 0x7e, 1, 1, 1, 1, 0
        ]
    );
}

/// NORM_IGNORESYMBOLS drops SM 6-11 (nt4 55 hyphen SM 6, 42 space SM 7, 46 '$' SM 7) but not
/// the NT table's digits, which are SM 12 (nt4 59 '1' 12 33, 60 '2' 12 51).
#[test]
fn ignore_symbols() {
    assert_eq!(cmp(EN_US, NORM_IGNORESYMBOLS, "a-b", "ab"), Equal);
    assert_eq!(cmp(EN_US, NORM_IGNORESYMBOLS, "a b$", "ab"), Equal);
    assert_eq!(cmp(EN_US, NORM_IGNORESYMBOLS, "10", "2"), Less);
    assert_eq!(cmp(EN_US, 0, "a b", "ab"), Less);
}

/// Czech (nt4 52188-52194, COMPRESSION TWO "ch" 14 46): "ch" is one letter after h (nt4 114,
/// 14 44), also at the end of the string (Erratum 6); in the default sort it is c then h.
#[test]
fn czech_contraction() {
    assert_eq!(key("ch", 0x405, 0), [0x0e, 0x2e, 1, 1, 1, 1, 0]);
    assert_eq!(cmp(0x405, 0, "ch", "h"), Greater);
    assert_eq!(cmp(0x405, 0, "Ch", "ch"), Greater);
    assert_eq!(cmp(EN_US, 0, "ch", "h"), Less);
    assert_eq!(cmp(0x405, 0, "cha", "hz"), Greater);
}

/// Hungarian (nt4 52210-52244, THREE "dzs" 14 30; DOUBLECOMPRESSION 0x40e): "ddzs" sorts as
/// "dzsdzs" (UCODEREF 3.1.5.2.5).
#[test]
fn hungarian_double_compression() {
    assert_eq!(key("ddzs", 0x40e, 0), key("dzsdzs", 0x40e, 0));
    assert_eq!(key("dzs", 0x40e, 0), [0x0e, 0x1e, 1, 1, 1, 1, 0]);
}

/// French (REVERSEDIACRITICS, nt4 52111): diacritics compare from the end. ô is 14 124 18 2
/// (nt4 250), é 14 33 14 2 (nt4 239): English sorts coté < côte, French côte < coté.
#[test]
fn french_reverse_diacritics() {
    assert_eq!(cmp(EN_US, 0, "coté", "côte"), Less);
    assert_eq!(cmp(0x40c, 0, "côte", "coté"), Less);
    // côte's DWs 2 18 2 2: the leading 2 removed, the rest stored right to left.
    assert_eq!(
        key("côte", 0x40c, 0),
        [
            0x0e, 0x0a, 0x0e, 0x7c, 0x0e, 0x99, 0x0e, 0x21, 1, 2, 2, 0x12, 1, 1, 1, 0
        ]
    );
}

/// Kana (UCODEREF 3.1.5.2.14 EASTASIA_SPECIAL): あ is 3 2 2 39 (nt4 4344), ア 3 2 2 7 (nt4
/// 4434), ぁ 3 2 2 37 (nt4 4343). The UW is (KANA 34, AW); X = (CW | 0xc4), W4 = X &
/// ISOLATE_SMALL (0xc6, Open 7), W6 = X & ISOLATE_KANA (0xe4), W7 = X & ISOLATE_WIDTH (0xc5).
#[test]
fn kana() {
    assert_eq!(
        key("あ", EN_US, 0),
        [
            0x22, 0x02, 1, 1, 1, 0xc6, 0xff, 0xe4, 0xff, 0xc5, 0xff, 1, 0
        ]
    );
    assert_eq!(
        key("ア", EN_US, 0),
        [
            0x22, 0x02, 1, 1, 1, 0xc6, 0xff, 0xc4, 0xff, 0xc5, 0xff, 1, 0
        ]
    );
    assert_eq!(cmp(EN_US, 0, "ア", "あ"), Less);
    assert_eq!(cmp(EN_US, NORM_IGNOREKANATYPE, "ア", "あ"), Equal);
    // Small kana first (Open 7, comparestring.wine), ahead of kana type and width; not with
    // NORM_IGNORENONSPACE.
    assert_eq!(cmp(EN_US, 0, "ぁ", "あ"), Less);
    assert_eq!(cmp(EN_US, 0, "ぁ", "ア"), Less);
    assert_eq!(
        cmp(EN_US, NORM_IGNOREKANATYPE | NORM_IGNOREWIDTH, "ぁ", "ア"),
        Less
    );
    assert_eq!(cmp(EN_US, NORM_IGNORENONSPACE, "ぁ", "あ"), Equal);
    // ゝ (nt4 4431, 3 0 2 39: AW 0 is PW_REPEAT) repeats か's weight (nt4 4353, 3 10 2 39).
    assert_eq!(
        key("かゝ", EN_US, 0),
        [
            0x22, 0x0a, 0x22, 0x0a, 1, 1, 1, 0xc6, 0xff, 0xe4, 0xff, 0xc5, 0xff, 1, 0
        ]
    );
}

/// Erratum 9: a repeat mark after an expansion (ß, nt4 52132: s s) repeats the expansion's last
/// character, never the placeholder weight SM 2 AW 0 (which would put a 0x00 among the Unicode
/// weights). Erratum 10: stacked nonspace marks saturate instead of wrapping.
#[test]
fn repeat_after_expansion_and_mark_stack() {
    assert_eq!(key("ß\u{309d}", EN_US, 0), key("sss", EN_US, 0));
    assert_eq!(key("æ\u{30fd}", EN_US, 0)[..6], key("aee", EN_US, 0)[..6]);
    // U+0301 adds 12 (nt4 664): 2 + 22 * 12 saturates at 0xff.
    let stacked: String = std::iter::once('e')
        .chain(std::iter::repeat_n('\u{301}', 22))
        .collect();
    assert_eq!(key(&stacked, EN_US, 0), [0x0e, 0x21, 1, 0xff, 1, 1, 1, 0]);
}

/// CJK Extension A (nt4 45517, 0x3400 5 16 2 2): two Unicode weights, (254, 255) then (AW, DW)
/// (UCODEREF 3.1.5.2.14 EXTENSION_A).
#[test]
fn extension_a() {
    assert_eq!(
        key("\u{3400}", EN_US, 0),
        [0xfe, 0xff, 0x10, 0x02, 1, 1, 1, 1, 0]
    );
}

/// Old Hangul (endnotes <5>-<9>): U+1100 U+1172 U+1161 is an old sequence (JAMOSORT U+1172's
/// record "0x1161 0x01 ..."). Leading index 0, vowel index 0x11, trailing 0 give the modern
/// syllable 0xac00 + 17 * 28 = 0xaddc (nt4 12036, 83 225); then (255, leading weight 3 from
/// U+1100's record), (255, vowel weight 0x38 from U+1172's), (255, trailing weight 0).
#[test]
fn old_hangul() {
    assert_eq!(
        key("\u{1100}\u{1172}\u{1161}", EN_US, 0),
        [
            0x53, 0xe1, 0xff, 0x03, 0xff, 0x38, 0xff, 0x00, 1, 1, 1, 1, 0
        ]
    );
    // A lone leading Jamo (Erratum 8): nt4 2442, 0x1100 4 82 2 2, is UW (82, 2), just before
    // the syllable U+AC00 (nt4 11558, 82 3 2 2), after Latin (Wine 12 agrees: a < U+1100).
    assert_eq!(key("\u{1100}", EN_US, 0), [0x52, 0x02, 1, 1, 1, 1, 0]);
    assert_eq!(cmp(EN_US, 0, "\u{1100}", "\u{ac00}"), Less);
    assert_eq!(cmp(EN_US, 0, "a", "\u{1100}"), Less);
}

/// Korean (UCODEREF 3.1.5.2.26): ideographs (SM 128-241) map to scripts 14 on, ahead of Latin.
#[test]
fn korean_script_map_puts_ideographs_first() {
    assert_eq!(cmp(EN_US, 0, "a", "\u{4e00}"), Less);
    assert_eq!(cmp(0x412, 0, "a", "\u{4e00}"), Greater);
    let m = korean_script_map();
    assert_eq!(
        (m[13], m[14], m[128], m[241], m[242]),
        (13, 128, 14, 127, 242)
    );
}

/// Code points with no row and no expansion are UNSORTABLE (UCODEREF 3.1.5.2.9), e.g. a NUL
/// (nt4 has no 0x0000 row), as LCMapString's documentation says of a counted terminator.
#[test]
fn unsortable() {
    assert_eq!(key("a\0", EN_US, 0), key("a", EN_US, 0));
}

// ---- The APIs' flags and errors (docs).

#[test]
fn compare_string_flags() {
    assert!(!invalid_flags(0));
    assert!(!invalid_flags(NORM_IGNORECASE | LOCALE_USE_CP_ACP));
    assert!(!invalid_flags(SORT_FLAGS));
    // SORT_DIGITSASNUMBERS is Windows 7 and later (docs); NT refuses it. Wine 12 accepts it
    // (comparestring.wine's `W 8` row), a difference from Wine.
    assert!(invalid_flags(SORT_DIGITSASNUMBERS));
    assert!(invalid_flags(0x8000_0000));
    assert!(invalid_flags(LCMAP_SORTKEY));
}

#[test]
fn lcmap_sortkey_api() {
    let a = u("A");
    let want = vec![0x0e, 0x02, 1, 1, 0x12, 1, 1, 0];
    // cchDest 0: the size.
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY, 1, &a, 0).map(|k| k.len()),
        Ok(8)
    );
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY, 1, &a, 8),
        Ok(want.clone())
    );
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY, 1, &a, 7),
        Err(ERROR_INSUFFICIENT_BUFFER)
    );
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY, 0, &a, 8),
        Err(ERROR_INVALID_PARAMETER)
    );
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY, 1, &a, -1),
        Err(ERROR_INVALID_PARAMETER)
    );
    assert_eq!(
        lcmap_sortkey(EN_US, NORM_IGNORECASE, 1, &a, 8),
        Err(ERROR_INVALID_FLAGS)
    );
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY | 0x100, 1, &a, 8),
        Err(ERROR_INVALID_FLAGS)
    );
    // NORM_IGNORECASE with LCMAP_SORTKEY.
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY | NORM_IGNORECASE, 1, &a, 8),
        Ok(vec![0x0e, 0x02, 1, 1, 1, 1, 0])
    );
    // LCMAP_BYTEREV swaps byte pairs; an odd last byte stays.
    assert_eq!(
        lcmap_sortkey(EN_US, LCMAP_SORTKEY | LCMAP_BYTEREV, 1, &a, 8),
        Ok(vec![0x02, 0x0e, 1, 1, 1, 0x12, 0, 1])
    );
}

/// compare() uses the locale set_locale chose on this thread.
#[test]
fn thread_locale() {
    set_locale(0x405);
    assert_eq!(compare(0, &u("ch"), &u("h")), Greater);
    set_locale(EN_US);
    assert_eq!(compare(0, &u("ch"), &u("h")), Less);
}

// ---- The Wine 12 matrix (comparestring.units x comparestring.wine).

/// Windows-1252 bytes 0x80-0x9f as UTF-16 (Microsoft's published code page 1252; the five
/// undefined bytes map to the C1 control of the same value, as MultiByteToWideChar does).
const CP1252_80: [u16; 32] = [
    0x20ac, 0x0081, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008d, 0x017d, 0x008f, 0x0090, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
    0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x009d, 0x017e, 0x0178,
];

fn cp1252(b: u8) -> u16 {
    match b {
        0x80..=0x9f => CP1252_80[usize::from(b - 0x80)],
        _ => u16::from(b),
    }
}

struct Row {
    kind: char,
    flags: u32,
    cells: Vec<char>,
}

fn wine_rows() -> Vec<Row> {
    include_str!("testdata/comparestring.wine")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let mut parts = l.splitn(3, ' ');
            let kind = parts.next().unwrap().chars().next().unwrap();
            let flags = u32::from_str_radix(parts.next().unwrap(), 16).unwrap();
            Row {
                kind,
                flags,
                cells: parts.next().unwrap().chars().collect(),
            }
        })
        .collect()
}

fn units() -> Vec<Vec<u16>> {
    include_str!("testdata/comparestring.units")
        .lines()
        .map(|l| {
            l.split_whitespace()
                .map(|h| u16::from_str_radix(h, 16).unwrap())
                .collect()
        })
        .collect()
}

fn sym(o: Ordering) -> char {
    match o {
        Less => '<',
        Equal => '=',
        Greater => '>',
    }
}

/// Every cell of the matrix where our result differs from Wine's, as "<kind> <flags> <a> <b>
/// wine <w> ours <o>" (the upper triangle; the lower one mirrors it).
fn wine_differences() -> Vec<String> {
    let units = units();
    let mut out = Vec::new();
    for row in wine_rows() {
        let strings: Vec<Vec<u16>> = match row.kind {
            'W' => units.clone(),
            _ => (0x20u8..=0xff).map(|b| vec![cp1252(b)]).collect(),
        };
        let n = strings.len();
        assert_eq!(row.cells.len(), n * n, "row {} {:x}", row.kind, row.flags);
        if row.kind == 'W' && invalid_flags(row.flags) {
            continue; // NT refuses the flags: see compare_string_flags.
        }
        for i in 0..n {
            for j in i + 1..n {
                let want = row.cells[i * n + j];
                let got = sym(compare_lcid(EN_US, row.flags, &strings[i], &strings[j]));
                if want != got {
                    let hex = |s: &[u16]| {
                        s.iter()
                            .map(|c| format!("{c:04x}"))
                            .collect::<Vec<_>>()
                            .join(".")
                    };
                    out.push(format!(
                        "{} {:x} {} {} wine {want} ours {got}",
                        row.kind,
                        row.flags,
                        hex(&strings[i]),
                        hex(&strings[j])
                    ));
                }
            }
        }
    }
    out
}

/// Code points whose NT 4.0-2003 weights differ from Windows 10's (the era Wine 12's results
/// follow): a cell where either string holds one is decided by NT's row, which wins over Wine's
/// answer (MS_SORT_SPEC.md). "nt4 N" / "win10 N" are the rows' lines, as SM AW DW CW.
const ERA_UNITS: &[(u16, &str)] = &[
    (0x0032, "digit 2: nt4 60 12 51 2 2; win10 31935 13 28 2 2"),
    (
        0x0081,
        "C1 control: nt4 139 6 31 2 2 (punctuation); win10 31730 12 250 30 2",
    ),
    (
        0x008d,
        "C1 control: nt4 151 6 43 2 2; win10 31745 12 250 42 2",
    ),
    (
        0x008f,
        "C1 control: nt4 153 6 45 2 2; win10 31747 12 250 44 2",
    ),
    (
        0x0090,
        "C1 control: nt4 154 6 46 2 2; win10 31748 12 250 45 2",
    ),
    (
        0x009d,
        "C1 control: nt4 167 6 59 2 2; win10 31761 12 250 58 2",
    ),
    (0x00a2, "cent: nt4 172 10 2 2 2; win10 29353 7 151 2 2"),
    (0x00a3, "pound: nt4 173 10 3 2 2; win10 29356 7 152 2 2"),
    (0x00a4, "currency: nt4 174 10 4 2 2; win10 29359 7 153 2 2"),
    (0x00a5, "yen: nt4 175 10 5 2 2; win10 29361 7 154 2 2"),
    (
        0x00ad,
        "soft hyphen: nt4 183 6 131 2 2 (punctuation); win10 76 0 0 0 0 (ignored)",
    ),
    (
        0x00b2,
        "superscript 2: nt4 188 12 51 2 14; win10 31942 13 28 2 14",
    ),
    (
        0x02c6,
        "modifier circumflex: nt4 628 7 67 3 2; win10 29212 7 67 2 2",
    ),
    (
        0x05d0,
        "Hebrew alef: nt4 1168 SM 18, below kana (KANA 34); win10 35035 SM 40, above",
    ),
    (
        0x0627,
        "Arabic alef: nt4 1206 19 11 8 2, below kana; win10 35083 41 11 2 2",
    ),
    (
        0x1100,
        "Jamo kiyeok: nt4 2442 4 82 2 2; win10 954 4 170 2 2",
    ),
    (
        0x1161,
        "Jamo a: nt4 2534 4 107 214 2; win10 1217 4 237 161 2",
    ),
    (
        0x11a8,
        "Jamo final kiyeok: nt4 2600 4 82 2 4; win10 499747 4 170 2 4",
    ),
    (0x2014, "em dash: nt4 2943 6 139 2 2; win10 28995 6 144 2 2"),
    (0x2020, "dagger: nt4 2955 10 15 2 2; win10 31231 11 37 2 2"),
    (
        0x2021,
        "double dagger: nt4 2956 10 16 2 2; win10 31232 11 38 2 2",
    ),
    (0x2022, "bullet: nt4 2957 10 17 2 2; win10 31233 11 39 2 2"),
    (
        0x2026,
        "ellipsis: nt4 2961 10 21 2 2; win10 30910 10 16 2 2",
    ),
    (
        0x2030,
        "per mille: nt4 2965 10 22 2 2; win10 31236 11 44 12 2",
    ),
    (0x20ac, "euro: nt4 3028 10 251 2 2; win10 29396 7 169 2 2"),
    (
        0x3099,
        "combining voiced mark: nt4 4427 1 0 1 0, a DW of 1 that GetWindowsSortKey trims as \
         <= MIN_DW; win10 144 1 0 3 0",
    ),
    (
        0x4e00,
        "ideograph one: nt4 22929 158 2 2 2; win10 1415 5 60 106 2",
    ),
    (
        0x4e01,
        "ideograph: nt4 22933 158 6 2 2; win10 1416 5 60 107 2",
    ),
    (
        0xac00,
        "Hangul ga: nt4 11558 82 3 2 2; win10 49065 192 3 2 2",
    ),
    (
        0xe000,
        "private use: nt4 4797 229 2 2 2; win10 41573 169 2 2 2",
    ),
    (
        0xfffd,
        "replacement character: no nt4 row (UNSORTABLE); win10 128 0 0 0 0",
    ),
];

/// Cells where the NT algorithm, not a weight, decides differently from Wine 12: (the flags rows
/// it applies to, or None for every row; a; b; why).
type Cell = (
    Option<&'static [u32]>,
    &'static str,
    &'static str,
    &'static str,
);
const LINGUISTIC_CASE: &str = "LINGUISTIC_IGNORECASE (Vista+, Open 5) as NORM_IGNORECASE: the \
    width bit stays (CASE_UPPER_MASK 0xe7), as the docs say it \"ignores only actual linguistic \
    casing\"; Wine 12 also ignores width";
const LINGUISTIC_DIACRITIC: &str = "LINGUISTIC_IGNOREDIACRITIC (Vista+, Open 5) as \
    NORM_IGNORENONSPACE: every diacritic weight is ignored; Wine 12 ignores precomposed \
    diacritics only, not separate nonspacing marks (the docs: \"does not always produce \
    predictable results when used with decomposed characters\")";
const ALGORITHM_CELLS: &[Cell] = &[
    (Some(&[0x10]), "0061", "ff21", LINGUISTIC_CASE),
    (Some(&[0x10]), "0061", "ff41", LINGUISTIC_CASE),
    (Some(&[0x10]), "0041", "ff21", LINGUISTIC_CASE),
    (Some(&[0x10]), "0041", "ff41", LINGUISTIC_CASE),
    (Some(&[0x10]), "0032", "00b2", LINGUISTIC_CASE),
    (Some(&[0x20]), "0061", "0061.0300", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "0041", "0061.0300", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "ff21", "0061.0300", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "ff41", "0061.0300", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "0061.0300", "00e0", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "0061.0300", "00c0", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "304b.3099", "304c", LINGUISTIC_DIACRITIC),
    // Under NORM_IGNORENONSPACE the small-kana W4 group gives way to `ff 02` (Open 7); Wine 12
    // keeps it under LINGUISTIC_IGNOREDIACRITIC, which it doesn't treat as NORM_IGNORENONSPACE.
    (Some(&[0x20]), "3042", "3041", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "30a2", "3041", LINGUISTIC_DIACRITIC),
    (Some(&[0x20]), "ff71", "3041", LINGUISTIC_DIACRITIC),
    (
        Some(&[0x20]),
        "0072.00e9.0073.0075.006d.00e9",
        "0072.0065.0301.0073.0075.006d.0065",
        LINGUISTIC_DIACRITIC,
    ),
    (
        Some(&[0x20]),
        "0072.0065.0073.0075.006d.0065",
        "0072.0065.0301.0073.0075.006d.0065",
        LINGUISTIC_DIACRITIC,
    ),
    (
        Some(&[0x20]),
        "0052.0065.0073.0075.006d.0065",
        "0072.0065.0301.0073.0075.006d.0065",
        LINGUISTIC_DIACRITIC,
    ),
    (
        Some(&[0x20]),
        "0052.0045.0053.0055.004d.0045",
        "0072.0065.0301.0073.0075.006d.0065",
        LINGUISTIC_DIACRITIC,
    ),
];

/// Every cell of comparestring.wine (Wine 12's CompareStringW over comparestring.units for each
/// flags row, and CompareStringA over the bytes 0x20-0xff) agrees with ours unless a listed
/// reason explains it; and every listed reason explains at least one cell. The `W 8` row
/// (SORT_DIGITSASNUMBERS) is refused on NT (compare_string_flags).
#[test]
fn wine_matrix() {
    let mut era_used = vec![false; ERA_UNITS.len()];
    let mut cell_used = vec![false; ALGORITHM_CELLS.len()];
    let mut unexplained = Vec::new();
    for d in wine_differences() {
        let f: Vec<&str> = d.split(' ').collect();
        let (flags, a, b) = (u32::from_str_radix(f[1], 16).unwrap(), f[2], f[3]);
        let cps: Vec<u16> = [a, b]
            .iter()
            .filter(|s| !s.is_empty())
            .flat_map(|s| s.split('.'))
            .map(|h| u16::from_str_radix(h, 16).unwrap())
            .collect();
        let mut explained = false;
        for (k, (c, _)) in ERA_UNITS.iter().enumerate() {
            if cps.contains(c) {
                era_used[k] = true;
                explained = true;
            }
        }
        for (k, (rows, ca, cb, _)) in ALGORITHM_CELLS.iter().enumerate() {
            if (a, b) == (*ca, *cb) && rows.is_none_or(|r| r.contains(&flags)) {
                cell_used[k] = true;
                explained = true;
            }
        }
        if !explained {
            unexplained.push(d);
        }
    }
    let mut stale: Vec<String> = Vec::new();
    for (k, used) in era_used.iter().enumerate() {
        if !used {
            stale.push(format!("ERA_UNITS {:04x}", ERA_UNITS[k].0));
        }
    }
    for (k, used) in cell_used.iter().enumerate() {
        if !used {
            let (_, a, b, _) = ALGORITHM_CELLS[k];
            stale.push(format!("ALGORITHM_CELLS {a} {b}"));
        }
    }
    assert!(
        unexplained.is_empty() && stale.is_empty(),
        "unexplained:\n{}\nexplaining nothing:\n{}",
        unexplained.join("\n"),
        stale.join("\n")
    );
}
