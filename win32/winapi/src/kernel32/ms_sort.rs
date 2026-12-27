// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// decimal_digit and append_digit_weights follow Wine's dlls/kernelbase/locale.c; the rest of
// this file is clean (plans/MS_SORT_SPEC.md; [MS-UCODEREF] 3.1.5.2; Microsoft Sorting Weight
// Table NT4-2003). See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/locale.c:
//   Copyright 1995 Martin von Loewis
//   Copyright 1998 David Lee Lambert
//   Copyright 2000 Julio César Gázquez
//   Copyright 2003 Jon Griffiths
//   Copyright 2005 Dmitry Timoshkov
//   Copyright 2002, 2019 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-file: clean (plans/MS_SORT_SPEC.md; [MS-UCODEREF] 3.1.5.2; Microsoft Sorting Weight Table NT4-2003; except decimal_digit and append_digit_weights)
//! String collation from Microsoft's published sorting data: CompareString's comparison and
//! LCMapString's LCMAP_SORTKEY, NT 4.0 through Server 2003 behaviour.
//!
//! Sources (except `decimal_digit` and `append_digit_weights`, marked `wine-port` below):
//! - [MS-UCODEREF] "Windows Protocols Unicode Reference" v20240423, section 3.1.5.2 (pages
//!   27-58) and Appendix A endnotes <4>-<14>: the sort-key pseudocode. The functions below are
//!   named after its procedures, and take its "Windows NT 4.0 through Windows Server 2003"
//!   branches (MAX_SPECIAL_CASE is SYMBOL_5; no 3-byte weights; 2- and 3-character contractions).
//! - Microsoft's "Windows NT 4.0 through Windows Server 2003 Sorting Weight Table" (Download
//!   Center id 10921), through `ms_sort_table`; and the Windows 10 table's header comments
//!   (columns, the "Äpple" key, the nlstrans contraction bits).
//! - Microsoft's API documentation of CompareString(Ex), LCMapString(Ex) and lstrcmp(i): flags,
//!   return values and errors.
//!
//! Where the pseudocode is incomplete or self-contradictory, the choice made is marked
//! "Erratum" or "Open" at the place it applies. In short:
//! - Erratum 1: MIN_CW is never defined (MIN_DW is defined twice); MIN_CW is 2, the "set by
//!   default" case bit the Windows 10 header documents and the Äpple key trims.
//! - Erratum 2: GetCaseWeight is undefined and the unmasked CW is appended; the case weight
//!   appended is CW & CaseMask, without the contraction bits (0xc0).
//! - Erratum 3: JAMO_SPECIAL and EXTENSION_A append MIN_CW to DiacriticWeights; it goes to
//!   CaseWeights.
//! - Erratum 4: IsReverseDW is undefined; it is "SortLocale is in SORTTABLES\REVERSEDIACRITICS".
//! - Erratum 5: the NT table's rows carry no contraction bits (the Windows 10 header: "0x40/0x80
//!   bits - Reserved for nlstrans, which uses these as flags for characters that may compress"):
//!   GetContractionType derives them from the locale's COMPRESSION rows, as nlstrans would.
//! - Erratum 6: SortkeyContractionHandler's bound (`SourceIndex + ContractionType >= Length`)
//!   would refuse a contraction that ends the string (Czech "ch" alone); the bound used is `>`.
//!   Its SourceIndex is IN only, so the caller skips the characters it consumed.
//! - Erratum 7: IsJamoTrailing (endnote <14>) tests NLS_CHAR_FIRST_VOWEL_JAMO, which would make
//!   every vowel trailing; it tests NLS_CHAR_FIRST_TRAILING_JAMO (0x11a8).
//! - Erratum 8: JAMO_SPECIAL's comment reads "0x1101 4 84 83 2" as AW 84, SM 83, and passes
//!   (DW, AW) to MakeUnicodeWeight. The table's columns say otherwise: U+1100 is `4 82 2 2` and
//!   the syllable U+AC00 (its first composition) `82 3 2 2`, U+1101 `4 84 83 2`, U+1102 `4 86
//!   167 2`, so the AW column is the script member (82, 84, 86: ascending, next to the
//!   syllables') and the DW column the primary weight, as EXTENSION_A's (AW, DW) does. Read
//!   literally, a lone U+1100 would be SM 2, ahead of every script.
//! - Erratum 9: EASTASIA_SPECIAL's repeat/cho-on look-back stops at an EXPANSION character and
//!   takes CorrectUnicodeWeight of its weights, which for an expansion-only code point are the
//!   placeholders SM 2 AW 0: a 0x00 byte inside the Unicode weights. The mark takes the weight
//!   of the expansion's last character instead (U+00DF U+309D sorts as "sss").
//! - Erratum 10: NONSPACE_MARK adds DWs without saying what happens past 255; the sum
//!   saturates, so it can never become 0x00 or 0x01.
//! - Erratum 11: the W6/W7 trims compare against 0xe4, but W7 (X & ISOLATE_WIDTH) is only ever
//!   0xc4 or 0xc5, so W7's trim never fires; kept as written (bytes only, no ordering effect).
//! - Open 1 (Wine-followed): PUNCTUATION stores Position = Length(UnicodeWeights), written in
//!   GetPositionSpecialWeight's form ((x << 2) | 0x8003, 3.1.5.2.15, which keeps 0/1 bytes out
//!   of the key). The pseudocode leaves the order of positions ambiguous; read literally it puts
//!   the earlier punctuation first ("-ab" < "a-b" < "ab-"). Wine 12's recorded results
//!   (comparestring.wine) put the later one first. Where the pseudocode is ambiguous and the
//!   table data doesn't decide, Wine 12's behaviour is followed (coordinator decision,
//!   2026-12-09); real Windows is unverified here (open question). So x is 0x1fff - Position.
//! - Open 7 (Wine-followed): EASTASIA_SPECIAL computes W4 = ExtraWeight & ISOLATE_SMALL for kana
//!   but ExtraWeightType keeps only W6 and W7, and ISOLATE_SMALL is undefined. Wine 12's
//!   recorded results order small kana (ぁ, CW 37) before full-size (あ, CW 39; ア; ｱ), ahead of
//!   kana type and width, so W4 is kept, for the same reason as Open 1: ISOLATE_SMALL is
//!   (bit 1, "small kana" in the CW bit layout) | CASE_EXTRA_WEIGHT_MASK, stored as a W4 group
//!   before the W6 and W7 groups, its trailing full-size values (0xc6) trimmed as W6's 0xe4 are.
//!   Under NORM_IGNORENONSPACE the pseudocode's `ff 02` stands in place of the W4 group (Wine 12:
//!   small and full-size kana compare equal with that flag).
//! - Open 2: TestHungarianCharacterSequences describes "ddzs" as "dzsdzs"; the contraction's
//!   weights are stored twice.
//! - Open 3: an EXPANSION weight read from a table row (SM 2, e.g. German phone book "Ä") names
//!   its expansion by its AW, an index into SORTTABLES\EXPANSION (the rows' comments: "A Umlaut
//!   -> AE" is AW 0, the first expansion); a code point with no row is looked up by code point.
//! - Open 4: NORM_IGNORESYMBOLS and SORT_STRINGSORT are documented for the APIs but not in the
//!   pseudocode: NORM_IGNORESYMBOLS drops code points of SM PUNCTUATION..=MAX_SPECIAL_CASE (6-11;
//!   SM 12 is digits in the NT table), SORT_STRINGSORT stores PUNCTUATION as a symbol.
//! - Open 5: LINGUISTIC_IGNORECASE / LINGUISTIC_IGNOREDIACRITIC are treated as NORM_IGNORECASE /
//!   NORM_IGNORENONSPACE (the documentation: "For many scripts (notably Latin scripts),
//!   NORM_IGNORECASE coincides with LINGUISTIC_IGNORECASE"); NT has neither (Vista+).
//! - Open 6: FindNewJamoState searches the records after the current one without skipping a
//!   record's own transitions; here a record's TransitionCount is read as the size of its
//!   subtree, and the search looks only at direct transitions (the same result for every valid
//!   sequence, see JAMOSORT's comment example).

use super::ms_sort_table::{Weights, table};
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------------------------
// Win32 flag values (winnls.h) and errors (winerror.h).

pub const NORM_IGNORECASE: u32 = 0x1;
pub const NORM_IGNORENONSPACE: u32 = 0x2;
pub const NORM_IGNORESYMBOLS: u32 = 0x4;
pub const SORT_DIGITSASNUMBERS: u32 = 0x8;
pub const LINGUISTIC_IGNORECASE: u32 = 0x10;
pub const LINGUISTIC_IGNOREDIACRITIC: u32 = 0x20;
pub const LCMAP_SORTKEY: u32 = 0x400;
pub const LCMAP_BYTEREV: u32 = 0x800;
pub const SORT_STRINGSORT: u32 = 0x1000;
pub const NORM_IGNOREKANATYPE: u32 = 0x1_0000;
pub const NORM_IGNOREWIDTH: u32 = 0x2_0000;
pub const NORM_LINGUISTIC_CASING: u32 = 0x0800_0000;
pub const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;

pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_INVALID_FLAGS: u32 = 1004;

/// The flags that change a sort key (CompareStringEx's and LCMapStringEx's documented list,
/// less SORT_DIGITSASNUMBERS, which is Windows 7 and later: NT refuses it).
const SORT_FLAGS: u32 = NORM_IGNORECASE
    | NORM_IGNORENONSPACE
    | NORM_IGNORESYMBOLS
    | LINGUISTIC_IGNORECASE
    | LINGUISTIC_IGNOREDIACRITIC
    | SORT_STRINGSORT
    | NORM_IGNOREKANATYPE
    | NORM_IGNOREWIDTH
    | NORM_LINGUISTIC_CASING;

/// The CompareString flags handled; any other is ERROR_INVALID_FLAGS. LOCALE_USE_CP_ACP only
/// selects CompareStringA's code page (lstrcmpA passes it).
pub const SUPPORTED_FLAGS: u32 = SORT_FLAGS | LOCALE_USE_CP_ACP;

/// Whether CompareString's `flags` are refused (ERROR_INVALID_FLAGS). SORT_DIGITSASNUMBERS is
/// refused as Windows before 7 refuses it, and reported (Wine 12 accepts it).
pub fn invalid_flags(flags: u32) -> bool {
    if flags & SORT_DIGITSASNUMBERS != 0 {
        crate::faked::faked!(
            kind: "flag",
            "kernel32",
            "CompareString SORT_DIGITSASNUMBERS refused (pre-Win7 behaviour; Wine accepts it)"
        );
    }
    flags & !SUPPORTED_FLAGS != 0
}

fn note_ignored_flags(flags: u32) {
    if flags & NORM_LINGUISTIC_CASING != 0 {
        crate::faked::faked!(
            kind: "flag",
            "kernel32",
            "sort NORM_LINGUISTIC_CASING ignored (no effect on NT sort keys)"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The sort locale of CompareString/lstrcmp (set by the call sites before each compare).

thread_local! {
    static SORT_LOCALE: Cell<u32> = const { Cell::new(0x409) };
}

/// Select the locale whose sort `compare` uses on this thread.
pub fn set_locale(lcid: u32) {
    SORT_LOCALE.with(|l| l.set(lcid));
}

/// Compare two UTF-16 strings (counts already applied) under CompareString `flags`, in the
/// thread's sort locale.
pub fn compare(flags: u32, a: &[u16], b: &[u16]) -> Ordering {
    compare_lcid(SORT_LOCALE.with(Cell::get), flags, a, b)
}

/// 3.1.5.2.1: compare the two strings' sort keys.
pub fn compare_lcid(lcid: u32, flags: u32, a: &[u16], b: &[u16]) -> Ordering {
    note_ignored_flags(flags);
    let ka = get_windows_sort_key(a, lcid, flags);
    let kb = get_windows_sort_key(b, lcid, flags);
    compare_sort_keys(&ka, &kb)
}

/// 3.1.5.2.2 CompareSortKeys: bytewise, then the shorter key first.
pub fn compare_sort_keys(a: &[u8], b: &[u8]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        match x.cmp(y) {
            Ordering::Equal => {}
            o => return o,
        }
    }
    a.len().cmp(&b.len())
}

/// LCMapStringW(LCMAP_SORTKEY): validate the arguments as the documentation lists, and make
/// the key. `cch_src` is the caller's count (0 is ERROR_INVALID_PARAMETER: "The application
/// cannot set this parameter to 0"), `src` the string it names (a terminator included in the
/// count is unsortable, so it changes nothing). `cch_dest` is the destination's size in bytes;
/// 0 asks for the size. Ok is the key (with its 0x00 terminator, LCMAP_BYTEREV applied); the
/// caller copies it unless `cch_dest` is 0, and returns its length. Err is the last error.
pub fn lcmap_sortkey(
    lcid: u32,
    flags: u32,
    cch_src: i32,
    src: &[u16],
    cch_dest: i32,
) -> Result<Vec<u8>, u32> {
    if flags & LCMAP_SORTKEY == 0 || flags & !(SORT_FLAGS | LCMAP_SORTKEY | LCMAP_BYTEREV) != 0 {
        return Err(ERROR_INVALID_FLAGS);
    }
    if cch_src == 0 || cch_dest < 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    note_ignored_flags(flags);
    let mut key = get_windows_sort_key(src, lcid, flags);
    if flags & LCMAP_BYTEREV != 0 {
        // "The LCMAP_BYTEREV flag only reverses an even number of bytes. The last byte
        // (odd-positioned) in the sort key is not reversed."
        for pair in key.chunks_exact_mut(2) {
            pair.swap(0, 1);
        }
    }
    if cch_dest != 0 && key.len() > usize::try_from(cch_dest).unwrap_or(0) {
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    Ok(key)
}

// ---------------------------------------------------------------------------------------------
// 3.1.5.2.4's constants.

const LCID_KOREAN: u32 = 0x0412;
const LCID_KOREAN_UNICODE_SORT: u32 = 0x01_0412;
const LCID_HUNGARIAN: u32 = 0x040e;

const SORTKEY_SEPARATOR: u8 = 0x01;
const SORTKEY_TERMINATOR: u8 = 0x00;

const UNSORTABLE: u8 = 0;
const NONSPACE_MARK: u8 = 1;
const EXPANSION: u8 = 2;
const EASTASIA_SPECIAL: u8 = 3;
const JAMO_SPECIAL: u8 = 4;
const EXTENSION_A: u8 = 5;
const PUNCTUATION: u8 = 6;
const SYMBOL_1: u8 = 7;
const SYMBOL_5: u8 = 11;
const LATIN: u8 = 14;
const KANA: u8 = 34;
const IDEOGRAPH: u8 = 128;
/// NT 4.0 through Server 2003: SYMBOL_5.
const MAX_SPECIAL_CASE: u8 = SYMBOL_5;
const FIRST_SCRIPT: u8 = LATIN;

const SCRIPT_MEMBER_EXT_A: u8 = 254;
const PRIMARY_WEIGHT_EXT_A: u8 = 255;

const MIN_DW: u8 = 2;
/// Erratum 1.
const MIN_CW: u8 = 2;

/// NT: CW & 0xc0 is 0xc0 for a 3-character contraction's start, 0x80 for a 2-character one's.
const CONTRACTION_3_MASK: u8 = 0xc0;

const CASE_UPPER_MASK: u8 = 0xe7;
const CASE_KANA_MASK: u8 = 0xdf;
const CASE_WIDTH_MASK: u8 = 0xfe;
const CASE_EXTRA_WEIGHT_MASK: u8 = 0xc4;
const ISOLATE_KANA: u8 = !CASE_KANA_MASK | CASE_EXTRA_WEIGHT_MASK;
const ISOLATE_WIDTH: u8 = !CASE_WIDTH_MASK | CASE_EXTRA_WEIGHT_MASK;
/// Open 7: CW bit 1 (small kana clear, full-size set).
const ISOLATE_SMALL: u8 = 0x02 | CASE_EXTRA_WEIGHT_MASK;

const PW_REPEAT: u8 = 0;
const MAX_SPECIAL_PW: u8 = 1;
const CHO_ON_PW_MASK: u8 = 0x87;
const MAP_INVALID_WEIGHT: u8 = 0xff;

const NLS_CHAR_FIRST_JAMO: u16 = 0x1100;
const NLS_CHAR_LAST_JAMO: u16 = 0x11f9;
const NLS_CHAR_FIRST_VOWEL_JAMO: u16 = 0x1160;
const NLS_CHAR_FIRST_TRAILING_JAMO: u16 = 0x11a8;
const NLS_JAMO_VOWEL_COUNT: u32 = 21;
const NLS_JAMO_TRAILING_COUNT: u32 = 28;
const NLS_HANGUL_FIRST_SYLLABLE: u32 = 0xac00;
const JAMO_FILLER: u16 = 0x1160;
const SCRIPT_MEMBER_EXTRA_UNICODE_WEIGHT: u8 = 255;

// ---------------------------------------------------------------------------------------------
// Indexes over the table's per-locale sections (built once).

#[derive(Default)]
struct CompressionIndex {
    two: HashMap<[u16; 2], Weights>,
    three: HashMap<[u16; 3], Weights>,
    starts_two: HashSet<u16>,
    starts_three: HashSet<u16>,
}

struct Indexes {
    exception: Vec<HashMap<u16, Weights>>,
    compression: Vec<CompressionIndex>,
}

fn indexes() -> &'static Indexes {
    static IX: OnceLock<Indexes> = OnceLock::new();
    IX.get_or_init(|| {
        let t = table();
        let exception = t
            .exception
            .iter()
            .map(|g| g.rows.iter().copied().collect())
            .collect();
        let compression = t
            .compression
            .iter()
            .map(|g| {
                let mut ix = CompressionIndex::default();
                for &(seq, w) in &g.two {
                    ix.two.insert(seq, w);
                    ix.starts_two.insert(seq[0]);
                }
                for &(seq, w) in &g.three {
                    ix.three.insert(seq, w);
                    ix.starts_three.insert(seq[0]);
                }
                ix
            })
            .collect();
        Indexes {
            exception,
            compression,
        }
    })
}

/// InitKoreanScriptMap (3.1.5.2.26).
fn korean_script_map() -> &'static [u8; 256] {
    static MAP: OnceLock<[u8; 256]> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map: [Option<u8>; 256] = [None; 256];
        for (counter, slot) in map.iter_mut().enumerate().take(usize::from(FIRST_SCRIPT)) {
            *slot = u8::try_from(counter).ok();
        }
        let mut new_script = FIRST_SCRIPT;
        for slot in map
            .iter_mut()
            .skip(usize::from(IDEOGRAPH))
            .take(241 - 128 + 1)
        {
            *slot = Some(new_script);
            new_script = new_script.wrapping_add(1);
        }
        for slot in map.iter_mut() {
            if slot.is_none() {
                *slot = Some(new_script);
                new_script = new_script.wrapping_add(1);
            }
        }
        let mut out = [0u8; 256];
        for (o, m) in out.iter_mut().zip(map) {
            *o = m.unwrap_or(0);
        }
        out
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnicodeWeight {
    script_member: u8,
    primary_weight: u8,
}

#[derive(Clone, Copy)]
struct SpecialWeight {
    position: u16,
    script_member: u8,
    primary_weight: u8,
}

#[derive(Clone, Copy)]
struct ExtraWeight {
    w4: u8,
    w6: u8,
    w7: u8,
}

/// One sort: the locale's sections and the flags' masks.
struct Sorter {
    locale: u32,
    flags: u32,
    case_mask: u8,
    is_korean_locale: bool,
    exception: Option<&'static HashMap<u16, Weights>>,
    compression: Option<&'static CompressionIndex>,
}

/// The sort locale an LCID names: its language and sort id (LANGID and SORTID bits; the
/// predefined defaults name no locale-specific section, so they sort as the default table).
fn sort_locale(lcid: u32) -> u32 {
    lcid & 0x000f_ffff
}

impl Sorter {
    fn new(lcid: u32, flags: u32) -> Sorter {
        let locale = sort_locale(lcid);
        let t = table();
        let ix = indexes();
        let exception = t
            .exception
            .iter()
            .position(|g| g.lcids.iter().any(|(id, _)| *id == locale))
            .and_then(|i| ix.exception.get(i));
        let compression = t
            .compression
            .iter()
            .position(|g| g.lcids.contains(&locale))
            .and_then(|i| ix.compression.get(i));
        // Open 5: the LINGUISTIC_* flags as their NORM_* counterparts.
        let mut flags = flags;
        if flags & LINGUISTIC_IGNORECASE != 0 {
            flags |= NORM_IGNORECASE;
        }
        if flags & LINGUISTIC_IGNOREDIACRITIC != 0 {
            flags |= NORM_IGNORENONSPACE;
        }
        let mut case_mask = 0xffu8;
        if flags & NORM_IGNORECASE != 0 {
            case_mask &= CASE_UPPER_MASK;
        }
        if flags & NORM_IGNOREKANATYPE != 0 {
            case_mask &= CASE_KANA_MASK;
        }
        if flags & NORM_IGNOREWIDTH != 0 {
            case_mask &= CASE_WIDTH_MASK;
        }
        Sorter {
            locale,
            flags,
            case_mask,
            is_korean_locale: locale == LCID_KOREAN || locale == LCID_KOREAN_UNICODE_SORT,
            exception,
            compression,
        }
    }

    /// GetCharacterWeights (3.1.5.2.9): the locale's EXCEPTION row, else the DEFAULT row, else
    /// EXPANSION (with weights 0) if the code point expands, else UNSORTABLE.
    fn get_character_weights(&self, c: u16) -> Weights {
        if let Some(w) = self.exception.and_then(|e| e.get(&c)) {
            return *w;
        }
        if let Some(Some(w)) = table().default.get(usize::from(c)) {
            return *w;
        }
        let sm = if expansion_by_code_point(c).is_some() {
            EXPANSION
        } else {
            // MS_SORT_SPEC.md: a code point the NT table doesn't list is UNSORTABLE, logged.
            log::debug!("ms_sort: U+{c:04X} has no NT sort weights: UNSORTABLE");
            UNSORTABLE
        };
        Weights {
            sm,
            aw: 0,
            dw: 0,
            cw: 0,
        }
    }

    /// Erratum 2: GetCaseWeight.
    fn get_case_weight(&self, w: Weights) -> u8 {
        w.cw & self.case_mask & !CONTRACTION_3_MASK
    }

    /// GetExpandedCharacters (3.1.5.2.11), with Open 3.
    fn get_expanded_characters(&self, c: u16) -> Option<[u16; 2]> {
        let w = self.get_character_weights(c);
        let from_row = self.exception.is_some_and(|e| e.contains_key(&c))
            || matches!(table().default.get(usize::from(c)), Some(Some(_)));
        if from_row && w.sm == EXPANSION {
            if let Some(&[_, a, b]) = table().expansion.get(usize::from(w.aw)) {
                return Some([a, b]);
            }
        }
        expansion_by_code_point(c)
    }

    /// GetExpansionWeights (3.1.5.2.10): two weights, or three when the second character
    /// expands again (U+FB03 ffi).
    fn get_expansion_weights(&self, c: u16) -> Vec<Weights> {
        let mut weights = Vec::with_capacity(3);
        let Some([first, second]) = self.get_expanded_characters(c) else {
            return weights;
        };
        weights.push(self.get_character_weights(first));
        let mut w = self.get_character_weights(second);
        if w.sm == EXPANSION {
            if let Some([a, b]) = self.get_expanded_characters(second) {
                weights.push(self.get_character_weights(a));
                w = self.get_character_weights(b);
            }
        }
        weights.push(w);
        weights
    }

    /// MakeUnicodeWeight (3.1.5.2.8).
    fn make_unicode_weight(&self, sm: u8, pw: u8, korean: bool) -> UnicodeWeight {
        let script_member = if korean {
            korean_script_map()
                .get(usize::from(sm))
                .copied()
                .unwrap_or(sm)
        } else {
            sm
        };
        UnicodeWeight {
            script_member,
            primary_weight: pw,
        }
    }

    /// CorrectUnicodeWeight (3.1.5.2.7).
    fn correct_unicode_weight(&self, w: Weights) -> UnicodeWeight {
        self.make_unicode_weight(w.sm, w.aw, self.is_korean_locale)
    }

    /// GetContractionType (3.1.5.2.6), NT branch, with Erratum 5: 3 for a character that
    /// starts a THREE row of the locale, 2 for one that starts a TWO row, else 0.
    fn get_contraction_type(&self, c: u16) -> u8 {
        match self.compression {
            Some(ix) if ix.starts_three.contains(&c) => 3,
            Some(ix) if ix.starts_two.contains(&c) => 2,
            _ => 0,
        }
    }

    /// TestHungarianCharacterSequences (3.1.5.2.5).
    fn test_hungarian_character_sequences(&self, s: &[u16], i: usize) -> bool {
        if self.locale != LCID_HUNGARIAN {
            return false;
        }
        match (s.get(i), s.get(i.wrapping_add(1))) {
            (Some(&a), Some(&b)) => self.get_character_weights(a) == self.get_character_weights(b),
            _ => false,
        }
    }

    /// SortkeyContractionHandler (3.1.5.2.12), with Erratum 6 and Open 2: the number of source
    /// characters consumed, or None.
    fn sortkey_contraction_handler(
        &self,
        s: &[u16],
        index: usize,
        hungarian: bool,
        len: usize,
        key: &mut Weighing,
    ) -> Option<usize> {
        let start = if hungarian {
            index.checked_add(1)?
        } else {
            index
        };
        if start.checked_add(len)? > s.len() {
            return None;
        }
        let ix = self.compression?;
        let seq = s.get(start..start.checked_add(len)?)?;
        let w = match *seq {
            [a, b] => *ix.two.get(&[a, b])?,
            [a, b, c] => *ix.three.get(&[a, b, c])?,
            _ => return None,
        };
        let times = if hungarian { 2 } else { 1 };
        for _ in 0..times {
            key.unicode.push(self.correct_unicode_weight(w));
            key.diacritic.push(w.dw);
            key.case.push(self.get_case_weight(w));
        }
        start.checked_add(len)?.checked_sub(index)
    }

    /// SpecialCaseHandler (3.1.5.2.14): the code points of SM 0 to MAX_SPECIAL_CASE. Returns
    /// the number of source characters consumed (1, more for an old Hangul sequence).
    fn special_case_handler(&self, s: &[u16], i: usize, w: Weights, key: &mut Weighing) -> usize {
        match w.sm {
            UNSORTABLE => {}
            NONSPACE_MARK => match key.diacritic.last_mut() {
                // Erratum 10: saturating, so a stack of marks can't wrap to the 0x00/0x01
                // terminator and separator values.
                Some(last) => *last = last.saturating_add(w.dw),
                None => key.diacritic.push(w.dw),
            },
            EXPANSION => {
                let c = s.get(i).copied().unwrap_or(0);
                for ew in self.get_expansion_weights(c) {
                    key.unicode.push(self.correct_unicode_weight(ew));
                    key.diacritic.push(ew.dw);
                    key.case.push(self.get_case_weight(ew));
                }
            }
            PUNCTUATION if self.flags & SORT_STRINGSORT == 0 => {
                // Open 1.
                let position = u16::try_from(key.unicode.len()).unwrap_or(u16::MAX);
                let uw = self.make_unicode_weight(w.sm, w.aw, false);
                key.special.push(SpecialWeight {
                    position: get_position_special_weight(position),
                    script_member: uw.script_member,
                    primary_weight: uw.primary_weight,
                });
            }
            // Symbols, and PUNCTUATION under SORT_STRINGSORT (Open 4).
            PUNCTUATION..=SYMBOL_5 => {
                key.unicode.push(self.correct_unicode_weight(w));
                key.diacritic.push(w.dw);
                key.case.push(self.get_case_weight(w));
            }
            EASTASIA_SPECIAL => self.east_asia_special(s, i, w, key),
            JAMO_SPECIAL => {
                let c = s.get(i).copied().unwrap_or(0);
                if is_jamo_leading(c) {
                    let read = self.map_old_hangul_sort_key(s, i, key);
                    if read > 0 {
                        return read;
                    }
                }
                // Erratum 8: the Jamo's real SM is in the AW column and its real AW in the DW
                // column, as EXTENSION_A's are.
                key.unicode
                    .push(self.make_unicode_weight(w.aw, w.dw, self.is_korean_locale));
                key.diacritic.push(MIN_DW);
                key.case.push(MIN_CW); // Erratum 3.
            }
            EXTENSION_A => {
                key.unicode.push(self.make_unicode_weight(
                    SCRIPT_MEMBER_EXT_A,
                    PRIMARY_WEIGHT_EXT_A,
                    self.is_korean_locale,
                ));
                key.unicode
                    .push(self.make_unicode_weight(w.aw, w.dw, false));
                key.diacritic.push(MIN_DW);
                key.case.push(MIN_CW); // Erratum 3.
            }
            _ => {}
        }
        1
    }

    /// SpecialCaseHandler's EASTASIA_SPECIAL case: kana, and the repeat and cho-on marks, which
    /// take the weight of the kana before them.
    fn east_asia_special(&self, s: &[u16], i: usize, w: Weights, key: &mut Weighing) {
        let primary_weight = w.aw;
        let extra_weight = (w.cw & self.case_mask) | CASE_EXTRA_WEIGHT_MASK;
        if primary_weight <= MAX_SPECIAL_PW {
            // Repeat or cho-on. With nothing usable before it, the invalid (highest) weight.
            let mut uw = UnicodeWeight {
                script_member: MAP_INVALID_WEIGHT,
                primary_weight: MAP_INVALID_WEIGHT,
            };
            let mut prev = i;
            while let Some(p) = prev.checked_sub(1) {
                prev = p;
                let pw = self.get_character_weights(s.get(p).copied().unwrap_or(0));
                if pw.sm < EASTASIA_SPECIAL && pw.sm != EXPANSION {
                    // UNSORTABLE or NONSPACE_MARK: look further back.
                    continue;
                }
                if pw.sm == EASTASIA_SPECIAL {
                    if pw.aw <= MAX_SPECIAL_PW {
                        continue;
                    }
                    uw = self.make_unicode_weight(KANA, pw.aw, self.is_korean_locale);
                    if primary_weight != PW_REPEAT {
                        uw.primary_weight &= CHO_ON_PW_MASK;
                    }
                    // The pseudocode leaves "APPEND ExtraWeight to ExtraWeights" commented out
                    // here: a repeat or cho-on adds no extra weight.
                } else if pw.sm == EXPANSION {
                    // Erratum 9: an expansion's placeholder weights (SM 2, AW 0) would put a
                    // 0x00 byte in the Unicode weights; the mark repeats the expansion's last
                    // character instead (invalid weight if it has none).
                    let c = s.get(p).copied().unwrap_or(0);
                    if let Some(last) = self.get_expansion_weights(c).last() {
                        if last.sm > MAX_SPECIAL_CASE {
                            uw = self.correct_unicode_weight(*last);
                        }
                    }
                } else {
                    uw = self.correct_unicode_weight(pw);
                }
                break;
            }
            key.unicode.push(uw);
        } else {
            key.unicode
                .push(self.make_unicode_weight(KANA, w.aw, self.is_korean_locale));
            key.extra.push(ExtraWeight {
                w4: extra_weight & ISOLATE_SMALL,
                w6: extra_weight & ISOLATE_KANA,
                w7: extra_weight & ISOLATE_WIDTH,
            });
        }
        key.diacritic.push(w.dw);
        key.case.push(MIN_CW);
    }

    /// MapOldHangulSortKey (endnote <5>): the number of characters an old Hangul sequence at
    /// `index` takes (0: none).
    fn map_old_hangul_sort_key(&self, s: &[u16], index: usize, key: &mut Weighing) -> usize {
        let mut current = index;
        let mut info = JamoSortInfo::default();
        let mut class = get_jamo_composition(s, &mut current, JamoClass::Leading, &mut info);
        if class == JamoClass::Vowel {
            class = get_jamo_composition(s, &mut current, JamoClass::Vowel, &mut info);
        }
        if class == JamoClass::Trailing {
            get_jamo_composition(s, &mut current, JamoClass::Trailing, &mut info);
        }
        if !info.old_hangul {
            return 0;
        }
        let mut modern = u32::from(info.leading_index)
            .wrapping_mul(NLS_JAMO_VOWEL_COUNT)
            .wrapping_add(u32::from(info.vowel_index))
            .wrapping_mul(NLS_JAMO_TRAILING_COUNT)
            .wrapping_add(u32::from(info.trailing_index))
            .wrapping_add(NLS_HANGUL_FIRST_SYLLABLE);
        if info.filler_used {
            modern = modern.wrapping_sub(1);
            if modern < NLS_HANGUL_FIRST_SYLLABLE {
                modern = 0x326e;
            }
            info.leading_weight = info.leading_weight.wrapping_add(0x80);
        }
        let w = self.get_character_weights(u16::try_from(modern).unwrap_or(0));
        key.unicode.push(self.correct_unicode_weight(w));
        for extra in [info.leading_weight, info.vowel_weight, info.trailing_weight] {
            key.unicode.push(self.make_unicode_weight(
                SCRIPT_MEMBER_EXTRA_UNICODE_WEIGHT,
                extra,
                false,
            ));
        }
        current.saturating_sub(index)
    }
}

/// GetPositionSpecialWeight (3.1.5.2.15), with Open 1: a later position sorts first.
fn get_position_special_weight(position: u16) -> u16 {
    0x1fff_u16.saturating_sub(position).wrapping_shl(2) | 0x8003
}

/// SORTTABLES\EXPANSION's row for `c`.
fn expansion_by_code_point(c: u16) -> Option<[u16; 2]> {
    table()
        .expansion
        .iter()
        .find(|e| e[0] == c)
        .map(|&[_, a, b]| [a, b])
}

// ---------------------------------------------------------------------------------------------
// The Korean Jamo state machine (3.1.5.2.17-3.1.5.2.25, endnotes <5>-<14>).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JamoClass {
    Leading,
    Vowel,
    Trailing,
    Invalid,
}

#[derive(Default)]
struct JamoSortInfo {
    old_hangul: bool,
    filler_used: bool,
    leading_index: u8,
    vowel_index: u8,
    trailing_index: u8,
    leading_weight: u8,
    vowel_weight: u8,
    trailing_weight: u8,
}

/// JamoStateDataType: the record's fields, and where it is (JAMOSORT entry, record).
#[derive(Clone, Copy)]
struct JamoStateData {
    old_hangul: bool,
    leading_index: u8,
    vowel_index: u8,
    trailing_index: u8,
    extra_weight: u8,
    transition_count: usize,
    entry: usize,
    record: usize,
}

fn jamo_state_from(entry: usize, record: usize) -> Option<JamoStateData> {
    let row = table().jamo.get(entry)?.rows.get(record)?;
    let f = |i: usize| row.get(i).copied().unwrap_or(0);
    let b = |i: usize| u8::try_from(f(i)).unwrap_or(0);
    Some(JamoStateData {
        old_hangul: f(1) != 0,
        leading_index: b(2),
        vowel_index: b(3),
        trailing_index: b(4),
        extra_weight: b(5),
        transition_count: usize::try_from(f(6)).unwrap_or(0),
        entry,
        record,
    })
}

/// GetJamoStateData (endnote <7>): record 0 of the character's JAMOSORT section.
fn get_jamo_state_data(c: u16) -> Option<JamoStateData> {
    let entry = table().jamo.iter().position(|j| j.lead == c)?;
    jamo_state_from(entry, 0)
}

/// FindNewJamoState (3.1.5.2.19), with Open 6.
fn find_new_jamo_state(c: u16, state: JamoStateData) -> Option<JamoStateData> {
    let rows = &table().jamo.get(state.entry)?.rows;
    let end = state
        .record
        .checked_add(state.transition_count)?
        .checked_add(1)?;
    let mut r = state.record.checked_add(1)?;
    while r < end {
        let candidate = jamo_state_from(state.entry, r)?;
        if rows.get(r)?.first().copied() == Some(u32::from(c)) {
            return Some(candidate);
        }
        r = r.checked_add(candidate.transition_count)?.checked_add(1)?;
    }
    None
}

/// UpdateJamoSortInfo (endnote <9>).
fn update_jamo_sort_info(class: JamoClass, d: &JamoStateData, info: &mut JamoSortInfo) {
    info.old_hangul |= d.old_hangul;
    info.leading_index = info.leading_index.max(d.leading_index);
    info.vowel_index = info.vowel_index.max(d.vowel_index);
    info.trailing_index = info.trailing_index.max(d.trailing_index);
    match class {
        JamoClass::Leading => info.leading_weight = info.leading_weight.max(d.extra_weight),
        JamoClass::Vowel => info.vowel_weight = info.vowel_weight.max(d.extra_weight),
        JamoClass::Trailing => info.trailing_weight = info.trailing_weight.max(d.extra_weight),
        JamoClass::Invalid => {}
    }
}

/// IsJamo (3.1.5.2.21).
fn is_jamo(c: u16) -> bool {
    (NLS_CHAR_FIRST_JAMO..=NLS_CHAR_LAST_JAMO).contains(&c)
}

/// IsJamoLeading (endnote <12>): for a Jamo.
fn is_jamo_leading(c: u16) -> bool {
    c < NLS_CHAR_FIRST_VOWEL_JAMO
}

/// IsJamoTrailing (endnote <14>), Erratum 7: for a Jamo.
fn is_jamo_trailing(c: u16) -> bool {
    c >= NLS_CHAR_FIRST_TRAILING_JAMO
}

/// GetJamoComposition (3.1.5.2.17).
fn get_jamo_composition(
    s: &[u16],
    current: &mut usize,
    class: JamoClass,
    info: &mut JamoSortInfo,
) -> JamoClass {
    let Some(&c) = s.get(*current) else {
        return JamoClass::Invalid;
    };
    let Some(mut state) = get_jamo_state_data(c) else {
        return JamoClass::Invalid;
    };
    update_jamo_sort_info(class, &state, info);
    *current = current.saturating_add(1);
    while let Some(&c) = s.get(*current) {
        if !is_jamo(c) {
            return JamoClass::Invalid;
        }
        if c == JAMO_FILLER {
            info.filler_used = true;
        }
        let new_class = if is_jamo_leading(c) {
            JamoClass::Leading
        } else if is_jamo_trailing(c) {
            JamoClass::Trailing
        } else {
            JamoClass::Vowel
        };
        if class != new_class {
            return new_class;
        }
        match find_new_jamo_state(c, state) {
            None => return new_class,
            Some(next) => state = next,
        }
        update_jamo_sort_info(class, &state, info);
        *current = current.saturating_add(1);
    }
    JamoClass::Invalid
}

// ---------------------------------------------------------------------------------------------
// GetWindowsSortKey (3.1.5.2.4).

#[derive(Default)]
struct Weighing {
    unicode: Vec<UnicodeWeight>,
    diacritic: Vec<u8>,
    case: Vec<u8>,
    extra: Vec<ExtraWeight>,
    special: Vec<SpecialWeight>,
}

/// Decode an ASCII or fullwidth decimal digit (`0..=9`).
// provenance: wine-port dlls/kernelbase/locale.c append_digit_weights (LGPL-2.1-or-later)
fn decimal_digit(c: u16) -> Option<u8> {
    if (0x0030..=0x0039).contains(&c) {
        Some(c.saturating_sub(0x0030) as u8)
    } else if (0xff10..=0xff19).contains(&c) {
        Some(c.saturating_sub(0xff10) as u8)
    } else {
        None
    }
}

/// Group up to 19 consecutive decimal digits into one numeric chunk for `SORT_DIGITSASNUMBERS`,
/// returning the index after the consumed chunk.
// provenance: wine-port dlls/kernelbase/locale.c append_digit_weights (LGPL-2.1-or-later)
fn append_digit_weights(
    sorter: &Sorter,
    source: &[u16],
    start: usize,
    key: &mut Weighing,
) -> usize {
    // Compare by significant digit count, then significant digits, then more leading zeros before
    // fewer, while keeping each digit's diacritic/case/width weights for width tie-breaking
    // (e.g. "123" < "１２３").
    const DIGIT_SM: u8 = 12;
    let mut end = start;
    let mut digits: [u8; 19] = [0; 19];
    let mut count = 0usize;
    while count < 19 {
        let Some(&u) = source.get(end) else {
            break;
        };
        let Some(d) = decimal_digit(u) else {
            break;
        };
        if let Some(slot) = digits.get_mut(count) {
            *slot = d;
        }
        let dw_cw = sorter.get_character_weights(u);
        key.diacritic.push(dw_cw.dw);
        key.case.push(sorter.get_case_weight(dw_cw));
        count = count.saturating_add(1);
        end = end.saturating_add(1);
    }
    let chunk = digits.get(..count).unwrap_or(&[]);
    let lz = chunk.iter().take_while(|&&d| d == 0).count();
    let sig = chunk.get(lz..).unwrap_or(&[]);
    key.unicode.push(sorter.make_unicode_weight(
        DIGIT_SM,
        10u8.saturating_add(sig.len() as u8),
        sorter.is_korean_locale,
    ));
    for &d in sig {
        key.unicode.push(sorter.make_unicode_weight(
            DIGIT_SM,
            10u8.saturating_add(d),
            sorter.is_korean_locale,
        ));
    }
    key.unicode.push(sorter.make_unicode_weight(
        DIGIT_SM,
        30u8.saturating_sub(lz as u8),
        sorter.is_korean_locale,
    ));
    end
}

/// The sort key of `source` in `lcid`'s sort under `flags` (NORM_*, SORT_STRINGSORT,
/// SORT_DIGITSASNUMBERS and LINGUISTIC_* bits; others are ignored).
pub fn get_windows_sort_key(source: &[u16], lcid: u32, flags: u32) -> Vec<u8> {
    let sorter = Sorter::new(lcid, flags);
    let flags = sorter.flags;
    let digits_as_numbers = flags & SORT_DIGITSASNUMBERS != 0;
    let mut key = Weighing::default();
    let mut i = 0usize;
    while let Some(&c) = source.get(i) {
        if digits_as_numbers && decimal_digit(c).is_some() {
            i = append_digit_weights(&sorter, source, i, &mut key);
            continue;
        }
        if digits_as_numbers
            && (0xd800..=0xdbff).contains(&c)
            && let Some(&lo) = source.get(i.saturating_add(1))
            && (0xdc00..=0xdfff).contains(&lo)
        {
            // Supplementary plane scalar (not in NT4 BMP table): sort after BMP scripts.
            let cp = 0x1_0000u32
                .saturating_add(u32::from(c.saturating_sub(0xd800)) << 10)
                .saturating_add(u32::from(lo.saturating_sub(0xdc00)));
            const SUPP_SM: u8 = 250;
            key.unicode.push(UnicodeWeight {
                script_member: SUPP_SM,
                primary_weight: ((cp >> 16) as u8).saturating_add(2),
            });
            key.unicode.push(UnicodeWeight {
                script_member: SUPP_SM,
                primary_weight: ((cp >> 8) as u8).max(2),
            });
            key.unicode.push(UnicodeWeight {
                script_member: SUPP_SM,
                primary_weight: (cp as u8).max(2),
            });
            i = i.saturating_add(2);
            continue;
        }
        let w = sorter.get_character_weights(c);
        // Open 4: NORM_IGNORESYMBOLS drops punctuation and symbols.
        if flags & NORM_IGNORESYMBOLS != 0 && (PUNCTUATION..=MAX_SPECIAL_CASE).contains(&w.sm) {
            i = i.saturating_add(1);
            continue;
        }
        let mut consumed = 1usize;
        if w.sm > MAX_SPECIAL_CASE {
            let hungarian = sorter.test_hungarian_character_sequences(source, i);
            let kind = sorter.get_contraction_type(c);
            let mut found = None;
            if kind == 3 {
                found = sorter.sortkey_contraction_handler(source, i, hungarian, 3, &mut key);
            }
            if found.is_none() && kind >= 2 {
                found = sorter.sortkey_contraction_handler(source, i, hungarian, 2, &mut key);
            }
            match found {
                Some(n) => consumed = n,
                None => {
                    key.unicode.push(sorter.correct_unicode_weight(w));
                    key.diacritic.push(w.dw);
                    key.case.push(sorter.get_case_weight(w));
                }
            }
        } else {
            consumed = sorter.special_case_handler(source, i, w, &mut key);
        }
        i = i.saturating_add(consumed.max(1));
    }
    build_sort_key(&sorter, key)
}

fn build_sort_key(sorter: &Sorter, mut key: Weighing) -> Vec<u8> {
    let flags = sorter.flags;
    let mut out = Vec::with_capacity(
        key.unicode
            .len()
            .saturating_mul(2)
            .saturating_add(key.diacritic.len())
            .saturating_add(key.case.len())
            .saturating_add(8),
    );
    for uw in &key.unicode {
        out.push(uw.script_member);
        out.push(uw.primary_weight);
    }
    out.push(SORTKEY_SEPARATOR);

    if flags & NORM_IGNORENONSPACE == 0 {
        // Erratum 4.
        let reverse = table().reverse_diacritics.contains(&sorter.locale);
        let dw = &mut key.diacritic;
        if reverse {
            // Remove from left to right, store from right to left.
            let lead = dw.iter().take_while(|&&d| d <= MIN_DW).count();
            out.extend(dw.iter().skip(lead).rev());
        } else {
            while dw.last().is_some_and(|&d| d <= MIN_DW) {
                dw.pop();
            }
            out.extend(dw.iter());
        }
    }
    out.push(SORTKEY_SEPARATOR);

    if flags & NORM_IGNORECASE == 0 || flags & NORM_IGNOREWIDTH == 0 {
        let cw = &mut key.case;
        while cw.last().is_some_and(|&c| c <= MIN_CW) {
            cw.pop();
        }
        out.extend(cw.iter());
    }
    out.push(SORTKEY_SEPARATOR);

    if !key.extra.is_empty() {
        // Open 7: the W4 group, or under NORM_IGNORENONSPACE the pseudocode's `ff 02` in its
        // place (Wine 12's recorded results: with NORM_IGNORENONSPACE small and full-size kana
        // compare equal). Each group's trailing defaults are trimmed (W4 0xc6, W6/W7 0xe4).
        let groups: [(fn(&ExtraWeight) -> u8, u8); 3] = [
            (|x| x.w4, ISOLATE_SMALL),
            (|x| x.w6, 0xe4),
            (|x| x.w7, 0xe4),
        ];
        for (k, (pick, default)) in groups.into_iter().enumerate() {
            if k == 0 && flags & NORM_IGNORENONSPACE != 0 {
                out.push(0xff);
                out.push(0x02);
                continue;
            }
            let mut end = key.extra.len();
            while end > 1 && key.extra.get(end.wrapping_sub(1)).map(pick) == Some(default) {
                end = end.wrapping_sub(1);
            }
            out.extend(key.extra.iter().take(end).map(pick));
            out.push(0xff);
        }
    }
    out.push(SORTKEY_SEPARATOR);

    for sw in &key.special {
        out.extend(sw.position.to_be_bytes());
        out.push(sw.script_member);
        out.push(sw.primary_weight);
    }
    out.push(SORTKEY_TERMINATOR);
    out
}

#[cfg(test)]
#[path = "ms_sort_tests.rs"]
mod tests;
