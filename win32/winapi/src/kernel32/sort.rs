// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/kernelbase/locale.c compare_string (LGPL-2.1-or-later)
//! Wine's string comparison (CompareStringEx's compare_string), with the default sort of
//! Wine's sortdefault.nls: the sort every locale here uses (en-US's, Wine's sort GUID
//! {00000001-57ee-1e5c-00b4-d0000bb1e11e}: no exception table, no compressions, flags 0).
//! Wine: dlls/kernelbase/locale.c compare_string, append_weights and their helpers.
//!
//! The tables are sortdefault.nls's (wine-12.0-rc1/nls, sha256 962e6c8f1ce4bcb4...):
//! nls_sortkeys.bin is the sortkey table's first 0x10000 entries (the default sort indexes it
//! by character), nls_sortexp.bin the 730 expansions, nls_jamo.bin the 357 jamo entries.
//!
//! Replaceable as a unit: this file and the three tables (registered in PROVENANCE.d/; to be
//! replaced by the clean sort from Microsoft's tables, plans/MS_SORT_SPEC.md).

// provenance: wine-port dlls/kernelbase/locale.c compare_string (LGPL-2.1-or-later)

/// A character's weights (Wine: union char_weights).
#[derive(Clone, Copy)]
struct Weights {
    primary: u8,
    script: u8,
    diacritic: u8,
    case: u8,
}

// provenance: wine-data nls/sortdefault.nls sortkeys, expansions, jamo tables (LGPL-2.1-or-later)
static KEYS: &[u8] = include_bytes!("nls_sortkeys.bin");
static EXPANSIONS: &[u8] = include_bytes!("nls_sortexp.bin");
static JAMO: &[u8] = include_bytes!("nls_jamo.bin");

const SCRIPT_UNSORTABLE: u8 = 0;
const SCRIPT_NONSPACE_MARK: u8 = 1;
const SCRIPT_EXPANSION: u8 = 2;
const SCRIPT_EASTASIA_SPECIAL: u8 = 3;
const SCRIPT_JAMO_SPECIAL: u8 = 4;
const SCRIPT_EXTENSION_A: u8 = 5;
const SCRIPT_PUNCTUATION: u8 = 6;
const SCRIPT_SYMBOL_1: u8 = 7;
const SCRIPT_SYMBOL_6: u8 = 12;
const SCRIPT_DIGIT: u8 = 13;
const SCRIPT_KANA: u8 = 34;
const SCRIPT_HEBREW: u8 = 40;
const SCRIPT_ARABIC: u8 = 41;
const SCRIPT_PUA_FIRST: u8 = 169;
const SCRIPT_PUA_LAST: u8 = 175;

const CASE_FULLWIDTH: u8 = 0x01;
const CASE_FULLSIZE: u8 = 0x02;
const CASE_SUBSCRIPT: u8 = 0x08;
const CASE_UPPER: u8 = 0x10;
const CASE_KATAKANA: u8 = 0x20;

pub const NORM_IGNORECASE: u32 = 0x1;
pub const NORM_IGNORENONSPACE: u32 = 0x2;
pub const NORM_IGNORESYMBOLS: u32 = 0x4;
pub const SORT_DIGITSASNUMBERS: u32 = 0x8;
pub const LINGUISTIC_IGNORECASE: u32 = 0x10;
pub const LINGUISTIC_IGNOREDIACRITIC: u32 = 0x20;
pub const SORT_STRINGSORT: u32 = 0x1000;
pub const NORM_IGNOREKANATYPE: u32 = 0x10000;
pub const NORM_IGNOREWIDTH: u32 = 0x20000;
pub const NORM_LINGUISTIC_CASING: u32 = 0x0800_0000;
pub const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;

// provenance: wine-port dlls/kernelbase/locale.c supported_flags (LGPL-2.1-or-later)
/// Wine: CompareStringEx's supported_flags (0x10000000: Arabic/Japanese/Hebrew diacritics).
pub const SUPPORTED_FLAGS: u32 = NORM_IGNORECASE
    | NORM_IGNORENONSPACE
    | NORM_IGNORESYMBOLS
    | SORT_STRINGSORT
    | NORM_IGNOREKANATYPE
    | NORM_IGNOREWIDTH
    | NORM_LINGUISTIC_CASING
    | LINGUISTIC_IGNORECASE
    | LINGUISTIC_IGNOREDIACRITIC
    | SORT_DIGITSASNUMBERS
    | 0x1000_0000
    | LOCALE_USE_CP_ACP;

fn u32_at(table: &[u8], i: usize) -> u32 {
    let at = i.wrapping_mul(4);
    match table.get(at..at.wrapping_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

// provenance: wine-port dlls/kernelbase/locale.c get_char_weights (LGPL-2.1-or-later)
/// Wine: get_char_weights (the default sort: no exception table).
fn weights_val(c: u16) -> u32 {
    u32_at(KEYS, c as usize)
}

fn weights(c: u16) -> Weights {
    let [primary, script, diacritic, case] = weights_val(c).to_le_bytes();
    Weights {
        primary,
        script,
        diacritic,
        case,
    }
}

/// An expansion's two characters (Wine: sort.expansions[idx].exp).
fn expansion(idx: u32) -> (u16, u16) {
    let v = u32_at(EXPANSIONS, idx as usize);
    ((v & 0xffff) as u16, (v >> 16) as u16)
}

/// A jamo entry (Wine: struct jamo_sort): is_old, leading, vowel, trailing, weight.
fn jamo(idx: usize) -> [u8; 5] {
    let at = idx.wrapping_mul(8);
    match JAMO.get(at..at.wrapping_add(5)) {
        Some(&[a, b, c, d, e]) => [a, b, c, d, e],
        _ => [0; 5],
    }
}

// provenance: wine-port dlls/kernelbase/locale.c sortkey (LGPL-2.1-or-later)
/// Wine: struct sortkey: appends past `max` are dropped.
#[derive(Default)]
struct Key {
    buf: Vec<u8>,
    max: usize,
}

impl Key {
    fn push(&mut self, v: u8) {
        if self.buf.len() < self.max {
            self.buf.push(v);
        }
    }
}

// provenance: wine-port dlls/kernelbase/locale.c compare_sortkeys (LGPL-2.1-or-later)
/// Wine: compare_sortkeys.
fn compare_keys(a: &Key, b: &Key, shorter_wins: bool) -> std::cmp::Ordering {
    let n = a.buf.len().min(b.buf.len());
    let ord = a.buf.get(..n).cmp(&b.buf.get(..n));
    if ord.is_ne() {
        return ord;
    }
    if shorter_wins {
        b.buf.len().cmp(&a.buf.len())
    } else {
        a.buf.len().cmp(&b.buf.len())
    }
}

// provenance: wine-port dlls/kernelbase/locale.c sortkey_state (LGPL-2.1-or-later)
/// Wine: struct sortkey_state.
#[derive(Default)]
struct State {
    primary: Key,
    diacritic: Key,
    case: Key,
    special: Key,
    extra: [Key; 4],
    primary_pos: usize,
}

impl State {
    /// Wine: init_sortkey_state.
    fn new(flags: u32, srclen: usize) -> State {
        let mut s = State::default();
        s.primary.max = srclen.saturating_mul(8);
        s.case.max = srclen.saturating_mul(3);
        s.special.max = srclen.saturating_mul(4);
        s.extra[2].max = srclen;
        s.extra[3].max = srclen;
        if flags & NORM_IGNORENONSPACE == 0 {
            s.diacritic.max = srclen.saturating_mul(3);
            s.extra[0].max = srclen;
            s.extra[1].max = srclen;
        }
        s
    }

    /// Wine: remove_unneeded_weights (the default sort has no FLAG_REVERSEDIACRITICS).
    fn remove_unneeded(&mut self) -> bool {
        const IGNORE: [u8; 4] = [
            0xc4 | CASE_FULLSIZE,
            0x03,
            0xc4 | CASE_KATAKANA,
            0xc4 | CASE_FULLWIDTH,
        ];
        let trim = |k: &mut Key, keep: &dyn Fn(u8) -> bool| {
            let n = k
                .buf
                .iter()
                .rposition(|&b| keep(b))
                .map_or(0, |i| i.wrapping_add(1));
            k.buf.truncate(n);
        };
        trim(&mut self.diacritic, &|b| b > 2);
        trim(&mut self.case, &|b| b > 2);
        if self.extra[2].buf.is_empty() {
            return false;
        }
        for (k, ign) in self.extra.iter_mut().zip(IGNORE) {
            trim(k, &|b| b != ign);
        }
        true
    }
}

// provenance: wine-port dlls/kernelbase/locale.c append_normal_weights (LGPL-2.1-or-later)
/// Wine: append_normal_weights (the default sort has no FLAG_HAS_3_BYTE_WEIGHTS).
fn append_normal(s: &mut State, mut w: Weights, flags: u32) {
    s.primary.push(w.script);
    s.primary.push(w.primary);
    if (SCRIPT_PUA_FIRST..=SCRIPT_PUA_LAST).contains(&w.script) {
        s.primary.push(w.diacritic);
        s.case.push(w.case);
        return;
    }
    if w.script <= SCRIPT_ARABIC && w.script != SCRIPT_HEBREW {
        if flags & LINGUISTIC_IGNOREDIACRITIC != 0 {
            w.diacritic = 2;
        }
        if flags & LINGUISTIC_IGNORECASE != 0 {
            w.case = 2;
        }
    }
    s.diacritic.push(w.diacritic);
    s.case.push(w.case);
}

// provenance: wine-port dlls/kernelbase/locale.c append_nonspace_weights (LGPL-2.1-or-later)
/// Wine: append_nonspace_weights: a mark adds its weight to the previous diacritic.
fn append_nonspace(key: &mut Key, mut w: Weights, flags: u32) {
    if flags & LINGUISTIC_IGNOREDIACRITIC != 0 {
        w.diacritic = 2;
    }
    match key.buf.last_mut() {
        Some(last) => *last = last.wrapping_add(w.diacritic),
        None => key.push(w.diacritic),
    }
}

// provenance: wine-port dlls/kernelbase/locale.c append_expansion_weights (LGPL-2.1-or-later)
/// Wine: append_expansion_weights, comparison side (is_compare TRUE).
fn append_expansion(s: &mut State, w: Weights, flags: u32) {
    if w.script == SCRIPT_UNSORTABLE {
        return;
    }
    if w.script == SCRIPT_NONSPACE_MARK {
        append_nonspace(&mut s.diacritic, w, flags);
        return;
    }
    append_normal(s, w, flags);
}

// provenance: wine-port dlls/kernelbase/locale.c get_digit_zero_char (LGPL-2.1-or-later)
/// Wine: get_digit_zero_char.
fn digit_zero(ch: u16) -> Option<u16> {
    const ZEROES: [u16; 28] = [
        0x0030, 0x0660, 0x06f0, 0x0966, 0x09e6, 0x0a66, 0x0ae6, 0x0b66, 0x0be6, 0x0c66, 0x0ce6,
        0x0d66, 0x0e50, 0x0ed0, 0x0f20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x1bb0, 0x1c40,
        0x1c50, 0xa620, 0xa8d0, 0xa900, 0xaa50, 0xff10,
    ];
    ZEROES
        .iter()
        .copied()
        .find(|&z| z <= ch && ch <= z.wrapping_add(9))
}

// provenance: wine-port dlls/kernelbase/locale.c append_digit_weights (LGPL-2.1-or-later)
/// Wine: append_digit_weights: the extra characters taken, or None (not a digit run).
fn append_digits(key: &mut Key, src: &[u16]) -> Option<usize> {
    let first = *src.first()?;
    let zero = digit_zero(first)?;
    let mut values: Vec<u8> = Vec::with_capacity(19);
    values.push(first.wrapping_sub(zero) as u8);
    for &c in src.iter().skip(1).take(18) {
        if c < zero || c > zero.wrapping_add(9) {
            break;
        }
        values.push(c.wrapping_sub(zero) as u8);
    }
    let len = values.len();
    let lzero = values.iter().position(|&v| v != 0).unwrap_or(len);
    key.push(SCRIPT_DIGIT);
    key.push(2);
    key.push((2usize.wrapping_add(len).wrapping_sub(lzero)) as u8);
    let mut val: u8 = 2;
    for (i, &v) in values.iter().enumerate().skip(lzero) {
        if len.wrapping_sub(i) % 2 == 1 {
            key.push((val << 4).wrapping_add(v).wrapping_add(2));
        } else {
            val = v.wrapping_add(2);
        }
    }
    key.push(0xfeu8.wrapping_sub(lzero as u8));
    Some(len.wrapping_sub(1))
}

// provenance: wine-port dlls/kernelbase/locale.c append_extra_kana_weights (LGPL-2.1-or-later)
/// Wine: append_extra_kana_weights.
fn append_extra_kana(
    keys: &mut [Key; 4],
    src: &[u16],
    mut pos: usize,
    case_mask: u8,
    w: &mut Weights,
) -> bool {
    let mut extra1: u8 = 3;
    let mut case_weight = w.case;
    if w.primary <= 1 {
        let mut found = false;
        while pos > 0 {
            pos = pos.wrapping_sub(1);
            let Some(&c) = src.get(pos) else { break };
            let mut prev = weights(c);
            if prev.script == SCRIPT_UNSORTABLE || prev.script == SCRIPT_NONSPACE_MARK {
                continue;
            }
            if prev.script == SCRIPT_EXPANSION {
                return false;
            }
            if prev.script != SCRIPT_EASTASIA_SPECIAL {
                *w = prev;
                return true;
            }
            if prev.primary <= 1 {
                continue;
            }
            case_weight = prev.case & case_mask;
            if w.primary == 1 {
                // prolonged sound mark
                prev.primary &= 0x87;
                case_weight &= !CASE_FULLWIDTH;
                case_weight |= w.case & CASE_FULLWIDTH;
            }
            extra1 = 4u8.wrapping_add(w.primary);
            w.primary = prev.primary;
            found = true;
            break;
        }
        if !found {
            return false;
        }
    }
    keys[0].push(0xc4 | (case_weight & CASE_FULLSIZE));
    keys[1].push(extra1);
    keys[2].push(0xc4 | (case_weight & CASE_KATAKANA));
    keys[3].push(0xc4 | (case_weight & CASE_FULLWIDTH));
    w.script = SCRIPT_KANA;
    true
}

// provenance: wine-port dlls/kernelbase/locale.c append_hangul_weights (LGPL-2.1-or-later)
/// Wine: append_hangul_weights: the extra characters taken.
fn append_hangul(key: &mut Key, src: &[u16]) -> usize {
    const HANGUL_SBASE: u16 = 0xac00;
    let at = |i: usize| src.get(i).copied();
    let mut leading_idx: usize = 0x115f - 0x1100;
    let mut vowel_idx: usize = 0x1160 - 0x1100;
    let mut trailing_idx: Option<usize> = None;
    let mut pos = 0usize;
    match at(pos) {
        Some(c @ 0x1100..=0x115f) => {
            leading_idx = c.wrapping_sub(0x1100) as usize;
            pos = 1;
        }
        Some(c @ 0xa960..=0xa97c) => {
            leading_idx = c.wrapping_sub(0xa960 - 0x100) as usize;
            pos = 1;
        }
        _ => {}
    }
    match at(pos) {
        Some(c @ 0x1160..=0x11a7) => {
            vowel_idx = c.wrapping_sub(0x1100) as usize;
            pos = pos.wrapping_add(1);
        }
        Some(c @ 0xd7b0..=0xd7c6) => {
            vowel_idx = c.wrapping_sub(0xd7b0 - 0x11d) as usize;
            pos = pos.wrapping_add(1);
        }
        _ => {}
    }
    match at(pos) {
        Some(c @ 0x11a8..=0x11ff) => {
            trailing_idx = Some(c.wrapping_sub(0x1100) as usize);
            pos = pos.wrapping_add(1);
        }
        Some(c @ 0xd7cb..=0xd7fb) => {
            trailing_idx = Some(c.wrapping_sub(0xd7cb - 0x134) as usize);
            pos = pos.wrapping_add(1);
        }
        _ => {}
    }
    let old = |i: usize| jamo(i)[0] != 0;
    if !old(leading_idx) && !old(vowel_idx) && trailing_idx.is_none_or(|t| !old(t)) {
        // not old Hangul: only the leading char; the rest goes in the next pass
        pos = 1;
        vowel_idx = 0x1160 - 0x1100;
        trailing_idx = None;
    }
    let (l, v) = (jamo(leading_idx), jamo(vowel_idx));
    let leading_off = l[1].max(v[1]) as u16;
    let vowel_off = l[2].max(v[2]) as u16;
    let mut trailing_off = l[3].max(v[3]) as u16;
    if let Some(t) = trailing_idx {
        trailing_off = trailing_off.max(jamo(t)[3] as u16);
    }
    let mut composed = HANGUL_SBASE
        .wrapping_add(
            leading_off
                .wrapping_mul(21)
                .wrapping_add(vowel_off)
                .wrapping_mul(28),
        )
        .wrapping_add(trailing_off);
    let mut filler_mask = 0u8;
    if leading_idx == 0x115f - 0x1100 || vowel_idx == 0x1160 - 0x1100 {
        filler_mask = 0x80;
        composed = composed.wrapping_sub(1);
    }
    if composed < HANGUL_SBASE {
        composed = 0x3260;
    }
    let w = weights(composed);
    key.push(w.script);
    key.push(w.primary);
    key.push(0xff);
    key.push(l[4] | filler_mask);
    key.push(0xff);
    key.push(v[4]);
    key.push(0xff);
    key.push(trailing_idx.map_or(2, |t| jamo(t)[4]));
    pos.wrapping_sub(1)
}

// provenance: wine-port dlls/kernelbase/locale.c append_weights (LGPL-2.1-or-later)
/// Wine: append_weights (is_compare TRUE): the characters taken.
fn append_weights(flags: u32, src: &[u16], pos: usize, case_mask: u8, s: &mut State) -> usize {
    let Some(&c) = src.get(pos) else { return 1 };
    let val = weights_val(c);
    let mut w = weights(c);
    // the expansion index (CASE_COMPR_6 masked off; the default sort has no compressions)
    let mut idx = (val >> 16) & !(0xc0 << 8);
    let mut ret = 1usize;
    w.case &= case_mask;
    let rest = src.get(pos..).unwrap_or(&[]);
    match w.script {
        SCRIPT_UNSORTABLE => {}
        SCRIPT_NONSPACE_MARK => append_nonspace(&mut s.diacritic, w, flags),
        SCRIPT_EXPANSION => {
            while w.script == SCRIPT_EXPANSION {
                let (e0, e1) = expansion(idx);
                let mut w0 = weights(e0);
                w0.case &= case_mask;
                append_expansion(s, w0, flags);
                idx = weights_val(e1) >> 16;
                w = weights(e1);
                w.case &= case_mask;
            }
            append_expansion(s, w, flags);
        }
        SCRIPT_EASTASIA_SPECIAL => {
            if !append_extra_kana(&mut s.extra, src, pos, case_mask, &mut w) {
                s.primary.push(0xff);
                s.primary.push(0xff);
            } else {
                w.case = 2;
                append_normal(s, w, flags);
            }
        }
        SCRIPT_JAMO_SPECIAL => {
            ret = ret.wrapping_add(append_hangul(&mut s.primary, rest));
            s.diacritic.push(2);
            s.case.push(2);
        }
        SCRIPT_EXTENSION_A => {
            s.primary.push(0xfd);
            s.primary.push(0xff);
            s.primary.push(w.primary);
            s.primary.push(w.diacritic);
            s.diacritic.push(2);
            s.case.push(2);
        }
        SCRIPT_PUNCTUATION if flags & SORT_STRINGSORT == 0 => {
            if flags & NORM_IGNORESYMBOLS == 0 {
                let total = s.primary.buf.len().wrapping_add(s.primary_pos);
                let len = ((total >> 1) as i32).wrapping_neg().wrapping_sub(1) as i16;
                if flags & LINGUISTIC_IGNORECASE != 0 {
                    w.case = 2;
                }
                if flags & LINGUISTIC_IGNOREDIACRITIC != 0 {
                    w.diacritic = 2;
                }
                s.special.push((len >> 8) as u8);
                s.special.push((len & 0xff) as u8);
                s.special.push(w.primary);
                s.special.push(w.case | (w.diacritic << 3));
            }
        }
        SCRIPT_PUNCTUATION | SCRIPT_SYMBOL_1..=SCRIPT_SYMBOL_6 => {
            if flags & NORM_IGNORESYMBOLS == 0 {
                s.primary.push(w.script);
                s.primary.push(w.primary);
                s.diacritic.push(w.diacritic);
                s.case.push(w.case);
            }
        }
        SCRIPT_DIGIT if flags & SORT_DIGITSASNUMBERS != 0 => {
            match append_digits(&mut s.primary, rest) {
                Some(n) => {
                    ret = ret.wrapping_add(n);
                    s.diacritic.push(w.diacritic);
                    s.case.push(w.case);
                }
                None => append_normal(s, w, flags),
            }
        }
        _ => append_normal(s, w, flags),
    }
    ret
}

// provenance: wine-port dlls/kernelbase/locale.c compare_string (LGPL-2.1-or-later)
/// Wine: compare_string with the default sort: <0, 0 or >0 as an Ordering.
pub fn compare(flags: u32, a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut case_mask: u8 = 0x3f;
    if flags & NORM_IGNORECASE != 0 {
        case_mask &= !(CASE_UPPER | CASE_SUBSCRIPT);
    }
    if flags & NORM_IGNOREWIDTH != 0 {
        case_mask &= !CASE_FULLWIDTH;
    }
    if flags & NORM_IGNOREKANATYPE != 0 {
        case_mask &= !CASE_KATAKANA;
    }
    // (NORM_LINGUISTIC_CASING picks a sort's linguistic exception table; the default sort
    // has none.)
    let mut s1 = State::new(flags, a.len());
    let mut s2 = State::new(flags, b.len());
    let (mut pos1, mut pos2) = (0usize, 0usize);
    while pos1 < a.len() || pos2 < b.len() {
        while pos1 < a.len() && s1.primary.buf.is_empty() {
            pos1 = pos1.wrapping_add(append_weights(flags, a, pos1, case_mask, &mut s1));
        }
        while pos2 < b.len() && s2.primary.buf.is_empty() {
            pos2 = pos2.wrapping_add(append_weights(flags, b, pos2, case_mask, &mut s2));
        }
        let len = s1.primary.buf.len().min(s2.primary.buf.len());
        if len == 0 {
            break;
        }
        let ord = s1.primary.buf.get(..len).cmp(&s2.primary.buf.get(..len));
        if ord.is_ne() {
            return ord;
        }
        // (len is at most either buffer's length.)
        s1.primary.buf = s1
            .primary
            .buf
            .get(len..)
            .map(<[_]>::to_vec)
            .unwrap_or_default();
        s2.primary.buf = s2
            .primary
            .buf
            .get(len..)
            .map(<[_]>::to_vec)
            .unwrap_or_default();
        s1.primary_pos = s1.primary_pos.wrapping_add(len);
        s2.primary_pos = s2.primary_pos.wrapping_add(len);
    }
    let ord = s1.primary.buf.len().cmp(&s2.primary.buf.len());
    if ord.is_ne() {
        return ord;
    }
    let extra1 = s1.remove_unneeded();
    let extra2 = s2.remove_unneeded();
    let ord = compare_keys(&s1.diacritic, &s2.diacritic, false);
    if ord.is_ne() {
        return ord;
    }
    let ord = compare_keys(&s1.case, &s2.case, false);
    if ord.is_ne() {
        return ord;
    }
    if extra1 && extra2 {
        for (i, (k1, k2)) in s1.extra.iter().zip(&s2.extra).enumerate() {
            let ord = compare_keys(k1, k2, i != 1);
            if ord.is_ne() {
                return ord;
            }
        }
    } else if extra1 != extra2 {
        return if extra1 {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    compare_keys(&s1.special, &s2.special, false)
}
