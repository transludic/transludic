// SPDX-License-Identifier: LGPL-2.1-or-later
//
// msvcrt's named locales: setlocale's locale-name matching ("English", "German_Germany.1252",
// "LC_COLLATE=...;LC_CTYPE=..."), the per-category merge with the current locale, the category
// names ("German_Germany.1252") and the LC_ALL name. Ported from Wine's dlls/msvcrt/locale.c
// (locale_to_sname, find_best_locale_proc, compare_info, remap_synonym, create_locinfo's name
// parsing and category merge, update_threadlocinfo_category's name, construct_lc_all, the
// grouping conversion), wine-12.0-rc1:
//
// Copyright 2000 Jon Griffiths
// Copyright 2010 Piotr Caban
//
// This library is free software; you can redistribute it and/or modify it under the terms of the
// GNU Lesser General Public License as published by the Free Software Foundation; either version
// 2.1 of the License, or (at your option) any later version.
//
// This library is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY;
// without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See
// the GNU Lesser General Public License for more details.
//
// provenance-file: wine-port dlls/msvcrt/locale.c locale_to_sname find_best_locale_proc compare_info remap_synonym create_locinfo update_threadlocinfo_category construct_lc_all (LGPL-2.1-or-later)
//
// Pure host-side logic over kernel32's carried locales (kernel32/locale.rs): it builds a
// `Spec` (each category's locale and code page, and its name); msvcrt/locale.rs (Apache) lays
// the threadlocinfo out in guest memory from it. Differences from Wine, all for locales kernel32
// doesn't carry: the search sees only de-DE and en-US (Wine enumerates every locale, neutral ones
// and alternate sorts too), so a name that would match another locale ("Eng" is en-GB's "ENG",
// "German_Switzerland") fails, with a faked mark; and only msvcr<110's rules are followed.

use crate::kernel32::{self as k32, Locale};

/// LC_ALL, LC_COLLATE, LC_CTYPE, LC_MONETARY, LC_NUMERIC, LC_TIME.
pub const LC_ALL: usize = 0;
pub const LC_COLLATE: usize = 1;
pub const LC_CTYPE: usize = 2;
pub const LC_MONETARY: usize = 3;
pub const LC_NUMERIC: usize = 4;
pub const LC_TIME: usize = 5;
pub const LC_MAX: usize = 5;

const MAX_ELEM_LEN: usize = 64;
const CP_UTF8: u32 = 65001;

const LOCALE_SENGLANGUAGE: u32 = 0x1001;
const LOCALE_SENGCOUNTRY: u32 = 0x1002;
const LOCALE_SABBREVLANGNAME: u32 = 0x3;
const LOCALE_SABBREVCTRYNAME: u32 = 0x7;
const LOCALE_SISO639LANGNAME: u32 = 0x59;
const LOCALE_SISO3166CTRYNAME: u32 = 0x5a;
const LOCALE_SNAME: u32 = 0x5c;
const LOCALE_IDEFAULTCODEPAGE: u32 = 0xb;
const LOCALE_IDEFAULTANSICODEPAGE: u32 = 0x1004;

/// One category of a locale: the locale (None: C) and its code page, and its name as setlocale
/// returns it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Cat {
    /// The carried locale's LCID, 0 for C.
    pub lcid: u32,
    pub cp: u32,
    pub name: String,
}

impl Cat {
    pub fn c() -> Cat {
        Cat {
            lcid: 0,
            cp: 0,
            name: "C".to_string(),
        }
    }
    pub fn locale(&self) -> Option<&'static Locale> {
        k32::carried().iter().find(|l| l.lcid == self.lcid)
    }
}

/// A whole locale: categories LC_COLLATE..LC_TIME (index 0, LC_ALL, is unused).
pub type Spec = [Cat; LC_MAX + 1];

pub fn c_spec() -> Spec {
    std::array::from_fn(|_| Cat::c())
}

/// Friendly country strings & language names abbreviations (msvcr<110's).
const COUNTRY_SYNONYMS: &[(&str, &str)] = &[
    ("american", "en"),
    ("american english", "en-US"),
    ("american-english", "en-US"),
    ("english-american", "en-US"),
    ("english-us", "en-US"),
    ("english-usa", "en-US"),
    ("us", "en-US"),
    ("usa", "en-US"),
    ("australian", "en-AU"),
    ("english-aus", "en-AU"),
    ("belgian", "nl-BE"),
    ("french-belgian", "fr-BE"),
    ("canadian", "en-CA"),
    ("english-can", "en-CA"),
    ("french-canadian", "fr-CA"),
    ("chinese", "zh-CN"),
    ("chinese-simplified", "zh-CN"),
    ("chinese-traditional", "zh-TW"),
    ("chs", "zh-CN"),
    ("cht", "zh-TW"),
    ("dutch-belgian", "nl-BE"),
    ("english-nz", "en-NZ"),
    ("uk", "en-GB"),
    ("english-uk", "en-GB"),
    ("french-swiss", "fr-CH"),
    ("swiss", "de-CH"),
    ("german-swiss", "de-CH"),
    ("italian-swiss", "it-CH"),
    ("german-austrian", "de-AT"),
    ("portuguese", "pt-BR"),
    ("portuguese-brazil", "pt-BR"),
    ("spanish-mexican", "es-MX"),
    ("norwegian-bokmal", "nb"),
    ("norwegian-nynorsk", "nn-NO"),
    ("spanish-modern", "es-ES"),
];

/// Map a synonym to an ISO code.
fn remap_synonym(name: &mut String) -> bool {
    match COUNTRY_SYNONYMS
        .iter()
        .find(|(s, _)| s.eq_ignore_ascii_case(name))
    {
        Some((_, iso)) => {
            *name = iso.to_string();
            true
        }
        None => false,
    }
}

const FOUND_SNAME: u32 = 0x4;
const FOUND_LANGUAGE: u32 = 0x2;
const FOUND_COUNTRY: u32 = 0x1;

struct Search {
    language: String,
    country: String,
    found: Option<&'static Locale>,
    match_flags: u32,
    allow_sname: bool,
}

fn lower(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Get and compare locale info with a given string.
fn compare_info(loc: &'static Locale, flags: u32, cmp: &str, exact: bool) -> bool {
    if cmp.is_empty() {
        return false;
    }
    let buff = match k32::info_w(loc, flags) {
        Ok(b) if !b.is_empty() => b,
        _ => return false,
    };
    // Partial matches are only allowed on language/country names.
    let len = cmp.chars().count();
    if exact || len <= 3 {
        lower(cmp) == lower(buff)
    } else {
        let head: String = buff.chars().take(len).collect();
        head.chars().count() == len && lower(cmp) == lower(&head)
    }
}

/// true: continue looking.
fn find_best_locale_proc(loc: &'static Locale, res: &mut Search) -> bool {
    let mut flags = 0;
    if res.allow_sname && compare_info(loc, LOCALE_SNAME, &res.language, true) {
        res.match_flags = FOUND_SNAME;
        res.found = Some(loc);
        return false;
    }
    // Check Language
    if compare_info(loc, LOCALE_SISO639LANGNAME, &res.language, true)
        || compare_info(loc, LOCALE_SABBREVLANGNAME, &res.language, true)
        || compare_info(loc, LOCALE_SENGLANGUAGE, &res.language, false)
    {
        flags |= FOUND_LANGUAGE;
    } else if res.match_flags & FOUND_LANGUAGE != 0 {
        return true;
    }
    // Check Country
    if compare_info(loc, LOCALE_SISO3166CTRYNAME, &res.country, true)
        || compare_info(loc, LOCALE_SABBREVCTRYNAME, &res.country, true)
        || compare_info(loc, LOCALE_SENGCOUNTRY, &res.country, false)
    {
        flags |= FOUND_COUNTRY;
    } else if flags == 0 && res.match_flags & FOUND_COUNTRY != 0 {
        return true;
    }
    if flags > res.match_flags {
        // Found a better match than previously
        res.match_flags = flags;
        res.found = Some(loc);
    }
    flags & (FOUND_LANGUAGE | FOUND_COUNTRY) != FOUND_LANGUAGE | FOUND_COUNTRY
}

/// A carried locale by name ("en-US"), or a neutral name's ("en"): IsValidLocaleName's set.
fn by_sname(name: &str) -> Option<&'static Locale> {
    let norm = name.replace('_', "-");
    k32::carried().iter().find(|l| {
        l.name.eq_ignore_ascii_case(&norm)
            || l.name
                .split('-')
                .next()
                .is_some_and(|lang| lang.eq_ignore_ascii_case(&norm))
    })
}

fn not_carried(what: &str) {
    crate::faked::faked!(
        kind: "refuses",
        "msvcrt",
        "setlocale: a locale name that matches no carried locale (only en-US and de-DE are carried) gives NULL; Wine may match another locale"
    );
    log::warn!("setlocale: {what:?} matches no carried locale");
}

/// Bytes as the ANSI code page's characters (locale names are ASCII in practice).
fn ansi(b: &[u8]) -> String {
    b.iter()
        .map(|&c| char::from_u32(u32::from(k32::cp1252_to_unicode(c))).unwrap_or('?'))
        .collect()
}

fn atoi(b: &[u8]) -> u32 {
    let mut v: u32 = 0;
    for &c in b.iter().take_while(|c| c.is_ascii_digit()) {
        v = v
            .wrapping_mul(10)
            .wrapping_add(u32::from(c.wrapping_sub(b'0')));
    }
    v
}

/// Find the locale and code page for a locale specification.
pub fn locale_to_sname(locale: &[u8]) -> Option<(&'static Locale, u32)> {
    let cp = locale.iter().position(|&c| c == b'.');
    let region = locale.iter().position(|&c| c == b'_');
    let loc: &'static Locale;
    if locale.is_empty() || (cp == Some(0) && region.is_none()) {
        loc = k32::by_lcid(k32::LCID_DEFAULT)?;
    } else {
        let lang_end = [region, cp]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(locale.len())
            .min(MAX_ELEM_LEN - 1);
        let mut language = ansi(locale.get(..lang_end).unwrap_or(b""));
        let country = match region {
            Some(r) => {
                let end = match cp {
                    Some(c) if c > r => c,
                    _ => locale.len(),
                };
                let end = end.min(r.saturating_add(MAX_ELEM_LEN));
                ansi(locale.get(r.saturating_add(1)..end).unwrap_or(b""))
            }
            None => String::new(),
        };
        let remapped = remap_synonym(&mut language);
        let mut search = Search {
            language,
            country,
            found: None,
            match_flags: 0,
            allow_sname: remapped,
        };
        if search.allow_sname {
            if let Some(l) = by_sname(&search.language) {
                search.match_flags = FOUND_SNAME;
                search.found = Some(l);
            }
        }
        if search.found.is_none() {
            for l in k32::carried() {
                if !find_best_locale_proc(l, &mut search) {
                    break;
                }
            }
            if search.match_flags == 0 {
                not_carried(&String::from_utf8_lossy(locale));
                return None;
            }
            // If we were given something that didn't match, fail
            if !search.language.is_empty()
                && search.match_flags & (FOUND_SNAME | FOUND_LANGUAGE) == 0
            {
                not_carried(&String::from_utf8_lossy(locale));
                return None;
            }
            if !search.country.is_empty() && search.match_flags & FOUND_COUNTRY == 0 {
                not_carried(&String::from_utf8_lossy(locale));
                return None;
            }
        }
        loc = search.found?;
    }
    // Obtain code page
    let rest = cp.and_then(|c| locale.get(c..));
    let head = |r: &[u8]| r.get(..r.len().min(4)).unwrap_or(b"").to_ascii_uppercase();
    let locale_cp = match rest {
        None => ansi_cp(loc),
        Some(r) if r.len() == 1 || head(r) == b".ACP" => ansi_cp(loc),
        Some(r) if head(r) == b".OCP" => {
            k32::info_number(loc, LOCALE_IDEFAULTCODEPAGE).unwrap_or(0)
        }
        Some(r) => atoi(r.get(1..).unwrap_or(b"")),
    };
    if locale_cp == 0 || !valid_code_page(locale_cp) {
        return None;
    }
    Some((loc, locale_cp))
}

fn ansi_cp(loc: &'static Locale) -> u32 {
    match k32::info_number(loc, LOCALE_IDEFAULTANSICODEPAGE) {
        Ok(0) | Err(_) => 1252, // GetACP
        Ok(cp) => cp,
    }
}

/// IsValidCodePage, narrowed to the code pages kernel32 converts (1252, UTF-8): Wine also takes
/// 437 and 850 (recorded: "German_Germany.850" and ".OCP" are German_Germany.850), refused here
/// with a faked mark, as are the others Wine knows.
fn valid_code_page(cp: u32) -> bool {
    if matches!(cp, 1252 | CP_UTF8) {
        return true;
    }
    if matches!(cp, 437 | 850 | 1250..=1258 | 874 | 932 | 936 | 949 | 950) {
        crate::faked::faked!(
            kind: "refuses",
            "msvcrt",
            "setlocale: a code page other than 1252 and UTF-8 (\".850\", \".OCP\") gives NULL: kernel32 doesn't convert it; Wine accepts it"
        );
    }
    false
}

/// The category name of a locale: "SENGLANGUAGE_SENGCOUNTRY.cp".
fn category_name(loc: &'static Locale, cp: u32) -> String {
    let lang = k32::info_w(loc, LOCALE_SENGLANGUAGE).unwrap_or("");
    let country = k32::info_w(loc, LOCALE_SENGCOUNTRY).unwrap_or("");
    format!("{lang}_{country}.{cp}")
}

fn named(loc: &'static Locale, cp: u32) -> Cat {
    Cat {
        lcid: loc.lcid,
        cp,
        name: category_name(loc, cp),
    }
}

/// setlocale's new locale for `category` and `locale` over the current one, or None.
pub fn create_spec(category: usize, locale: &[u8], old: &Spec) -> Option<Spec> {
    if category > LC_MAX {
        return None;
    }
    // Each category's (locale, cp), None for C.
    let mut want: [Option<(&'static Locale, u32)>; LC_MAX + 1] = [None; LC_MAX + 1];
    if locale == b"C" {
        // all C
    } else if locale.starts_with(b"LC_") {
        let mut rest = locale;
        loop {
            rest = rest.get(3..)?;
            let keys: [(&[u8], usize); 5] = [
                (b"COLLATE=", LC_COLLATE),
                (b"CTYPE=", LC_CTYPE),
                (b"MONETARY=", LC_MONETARY),
                (b"NUMERIC=", LC_NUMERIC),
                (b"TIME=", LC_TIME),
            ];
            let (key, i) = keys.iter().find(|(k, _)| rest.starts_with(k))?;
            rest = rest.get(key.len()..)?;
            let p = rest.iter().position(|&c| c == b';');
            let value = rest.get(..p.unwrap_or(rest.len()))?;
            let found = if value == b"C" {
                None
            } else {
                Some(locale_to_sname(value)?)
            };
            if let Some(w) = want.get_mut(*i) {
                *w = found;
            }
            match p.and_then(|p| rest.get(p.saturating_add(1)..)) {
                Some(next) if next.starts_with(b"LC_") => rest = next,
                _ => break,
            }
        }
    } else {
        let found = locale_to_sname(locale)?;
        for w in want.iter_mut().skip(1) {
            *w = Some(found);
        }
    }
    let spec: Spec = std::array::from_fn(|i| {
        let kept = old.get(i).cloned().unwrap_or_else(Cat::c);
        if i == LC_ALL || (category != LC_ALL && category != i) {
            return kept;
        }
        let cat = match want.get(i).copied().flatten() {
            Some((loc, cp)) => named(loc, cp),
            None => Cat::c(),
        };
        // msvcr<140: a UTF-8 LC_CTYPE keeps the current one.
        if i == LC_CTYPE && cat.cp == CP_UTF8 {
            return kept;
        }
        cat
    });
    Some(spec)
}

/// The string setlocale(LC_ALL, NULL) returns.
pub fn construct_lc_all(spec: &Spec) -> String {
    let [_, collate, ctype, monetary, numeric, time] = spec;
    let names = [collate, ctype, monetary, numeric, time];
    if names
        .windows(2)
        .all(|w| w.first().map(|c| &c.name) == w.last().map(|c| &c.name))
    {
        return collate.name.clone();
    }
    format!(
        "LC_COLLATE={};LC_CTYPE={};LC_MONETARY={};LC_NUMERIC={};LC_TIME={}",
        collate.name, ctype.name, monetary.name, numeric.name, time.name
    )
}

/// lconv's grouping bytes from a LOCALE_SGROUPING/SMONGROUPING string ("3;0" is 3, 0; "3;2" is
/// 3, 2, 127).
pub fn grouping(text: &str) -> Vec<u8> {
    let buf = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let (Some(&d), Some(b';')) = (buf.get(i), buf.get(i.saturating_add(1))) {
        out.push(d.wrapping_sub(b'0'));
        i = i.saturating_add(2);
    }
    let last = buf.get(i).copied().unwrap_or(b'0');
    out.push(last.wrapping_sub(b'0'));
    if last != b'0' {
        out.push(127);
    }
    out
}
