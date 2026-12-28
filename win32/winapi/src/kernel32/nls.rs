// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::Ptr;

#[win32_derive::dllexport]
pub fn GetACP(_ctx: &mut Context) -> u32 {
    1252 // windows-1252
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct CPINFO {
    pub MaxCharSize: u32,
    pub DefaultChar: [u8; 2],
    pub LeadByte: [u8; 12],
    /// Windows' CPINFO is 20 bytes: the three fields above come to 18, and the
    /// u32 alignment rounds it up. Spelled out because zerocopy won't derive
    /// IntoBytes for a struct that has padding it cannot see.
    pub _pad: [u8; 2],
}

pub const CP_ACP: u32 = 0;
pub const CP_OEMCP: u32 = 1;
pub const CP_MACCP: u32 = 2;
pub const CP_THREAD_ACP: u32 = 3;
pub const CP_SYMBOL: u32 = 42;
pub const CP_UTF7: u32 = 65000;

/// The header of the code page table a code page number names (Wine: dlls/kernelbase/locale.c
/// get_codepage_table): CP_ACP is 1252, CP_OEMCP 437, CP_MACCP 10000; CP_THREAD_ACP is resolved
/// by the caller (thread_code_page). UnicodeDefaultChar is the table's UniDefaultChar: 0x3f in
/// Wine's nls/c_437, c_850, c_1251, c_1252, c_936 and c_10000.nls headers, 0x30fb in c_932.nls,
/// 0xfffd for UTF-7 and UTF-8 (utf7_cpinfo, utf8_cpinfo). The double-byte ones (932, 936) carry
/// their lead-byte ranges; their conversion tables aren't carried (dbcs_to_unicode).
struct CpTable {
    code_page: u32,
    max_char_size: u32,
    unicode_default_char: u16,
    lead_bytes: [u8; 12],
}

fn cp_table(code_page: u32) -> Option<CpTable> {
    let (code_page, max_char_size, unicode_default_char) = match code_page {
        CP_UTF7 => (CP_UTF7, 5, 0xfffd),
        CP_UTF8 => (CP_UTF8, 4, 0xfffd),
        CP_ACP => (1252, 1, 0x3f),
        CP_OEMCP => (437, 1, 0x3f),
        CP_MACCP => (10000, 1, 0x3f),
        437 | 850 | 1251 | 1252 | 10000 => (code_page, 1, 0x3f),
        932 => (932, 2, 0x30fb),
        936 => (936, 2, 0x3f),
        _ => {
            if code_page != 42 {
                // Wine loads c_<cp>.nls for any code page it ships (the double-byte ones
                // included, with lead bytes); winapi knows only these.
                crate::faked::faked!(
                    "kernel32",
                    "GetCPInfo: a code page other than 437, 850, 932, 936, 1251, 1252, 10000, UTF-7, UTF-8 is reported as missing"
                );
            }
            return None;
        }
    };
    let mut lead_bytes = [0u8; 12];
    // At most 6 ranges: the pairs run out with the 12 bytes.
    for (pair, &(lo, hi)) in lead_bytes
        .chunks_exact_mut(2)
        .zip(super::dbcs::lead_byte_ranges(code_page).unwrap_or(&[]))
    {
        if let [a, b] = pair {
            *a = lo;
            *b = hi;
        }
    }
    Some(CpTable {
        code_page,
        max_char_size,
        unicode_default_char,
        lead_bytes,
    })
}

/// The code page CP_THREAD_ACP names: the thread locale's ANSI code page. Wine:
/// dlls/kernelbase/locale.c get_codepage_table (get_lcid_codepage of the TEB's CurrentLocale).
/// A locale without one (hi-IN, ka-GE: LOCALE_IDEFAULTANSICODEPAGE 0) is UTF-8, as Wine 12
/// answers (recorded: deusex-web tools/wineprobe/codepage_thread.c). Other code page numbers are
/// returned as they are.
pub(crate) fn thread_code_page(ctx: &mut Context, code_page: u32) -> u32 {
    if code_page != CP_THREAD_ACP {
        return code_page;
    }
    let lcid = super::thread_locale(ctx);
    match super::locale::ansi_code_page(lcid) {
        Some(0) => CP_UTF8,
        Some(cp) => cp,
        None => 1252,
    }
}

/// GetCPInfo. Wine: dlls/kernelbase/locale.c GetCPInfo and get_codepage_table: no CPINFO or a
/// code page without a table (CP_SYMBOL, an unknown number) is ERROR_INVALID_PARAMETER;
/// UTF-7 and UTF-8 have no table but answer MaxCharSize 5 and 4 (utf7_cpinfo, utf8_cpinfo);
/// CP_ACP is the ANSI code page (1252), CP_THREAD_ACP the thread locale's (thread_code_page),
/// CP_OEMCP the OEM one (437), CP_MACCP the Mac one (10000). Every table's default character is
/// '?'; the double-byte ones (932, 936) list their lead-byte ranges.
#[win32_derive::dllexport]
pub fn GetCPInfo(ctx: &mut Context, CodePage: u32, lpCPInfo: Ptr<CPINFO>) -> bool {
    let CodePage = thread_code_page(ctx, CodePage);
    let Some(table) = cp_table(CodePage) else {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let max = table.max_char_size;
    if lpCPInfo.addr == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let info = CPINFO {
        MaxCharSize: max,
        DefaultChar: [b'?', 0],
        LeadByte: table.lead_bytes,
        _pad: [0; 2],
    };
    let bytes = zerocopy::IntoBytes::as_bytes(&info);
    // (The fields only, not the padding: 18 bytes.)
    if !crate::guest::write_bytes(
        &mut ctx.memory,
        lpCPInfo.addr,
        bytes.get(..18).unwrap_or(bytes),
    ) {
        crate::guest::bad_pointer("GetCPInfo", lpCPInfo.addr);
        return false;
    }
    true
}

/// The name GetCPInfoEx reports for a code page: Wine's dlls/kernelbase/locale.c codepage_names
/// entries for the code pages cp_table knows.
fn cp_name(code_page: u32) -> &'static str {
    match code_page {
        437 => "OEM United States",
        850 => "OEM Multilingual Latin 1",
        932 => "ANSI/OEM Japanese Shift-JIS",
        936 => "ANSI/OEM Simplified Chinese GBK",
        1251 => "ANSI Cyrillic",
        1252 => "ANSI Latin 1",
        10000 => "Mac Roman",
        CP_UTF7 => "65000 (UTF-7)",
        CP_UTF8 => "65001 (UTF-8)",
        _ => "",
    }
}

/// CPINFOEX up to its CodePageName (24 bytes): GetCPInfo's fields, UnicodeDefaultChar at 18
/// and CodePage at 20. None, with ERROR_INVALID_PARAMETER, for a NULL CPINFOEX or a code page
/// cp_table doesn't know.
fn cpinfoex_head(CodePage: u32, lpCPInfoEx: u32) -> Option<(Vec<u8>, u32)> {
    let table = match cp_table(CodePage) {
        Some(table) if lpCPInfoEx != 0 => table,
        _ => {
            super::set_last_error(ERROR_INVALID_PARAMETER);
            return None;
        }
    };
    let mut head = Vec::with_capacity(24);
    head.extend_from_slice(&table.max_char_size.to_le_bytes());
    head.extend_from_slice(&[b'?', 0]);
    head.extend_from_slice(&table.lead_bytes);
    head.extend_from_slice(&table.unicode_default_char.to_le_bytes());
    head.extend_from_slice(&table.code_page.to_le_bytes());
    Some((head, table.code_page))
}

/// GetCPInfoExW. Wine: dlls/kernelbase/locale.c GetCPInfoExW: GetCPInfo's fields, the table's
/// UnicodeDefaultChar and CodePage (CP_ACP and the other aliases resolved), then the
/// NUL-terminated CodePageName (WCHAR[MAX_PATH] at 24); the rest of the name buffer is left
/// as it was. dwFlags is reserved and Wine ignores it.
#[win32_derive::dllexport]
pub fn GetCPInfoExW(ctx: &mut Context, CodePage: u32, dwFlags: u32, lpCPInfoEx: u32) -> bool {
    let _ = dwFlags;
    let CodePage = thread_code_page(ctx, CodePage);
    let Some((mut out, cp)) = cpinfoex_head(CodePage, lpCPInfoEx) else {
        return false;
    };
    for unit in cp_name(cp).encode_utf16().chain([0]) {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    if !crate::guest::write_user(&mut ctx.memory, lpCPInfoEx, &out) {
        crate::guest::bad_pointer("GetCPInfoExW", lpCPInfoEx);
        return false;
    }
    true
}

/// GetCPInfoExA. Wine: dlls/kernel32/locale.c GetCPInfoExA: GetCPInfoExW's result with the
/// name converted to the ANSI code page (CHAR[MAX_PATH] at 24). The names are ASCII. Wine
/// copies the whole 284-byte CPINFOEXA from the W result, so the bytes after the name's NUL
/// hold the wide name's leftovers; here they are left as they were.
#[win32_derive::dllexport]
pub fn GetCPInfoExA(ctx: &mut Context, CodePage: u32, dwFlags: u32, lpCPInfoEx: u32) -> bool {
    let _ = dwFlags;
    let CodePage = thread_code_page(ctx, CodePage);
    let Some((mut out, cp)) = cpinfoex_head(CodePage, lpCPInfoEx) else {
        return false;
    };
    out.extend_from_slice(cp_name(cp).as_bytes());
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, lpCPInfoEx, &out) {
        crate::guest::bad_pointer("GetCPInfoExA", lpCPInfoEx);
        return false;
    }
    true
}

// ---- Wine's character tables
//
// Wine 12.0-rc1's nls/sortdefault.nls (sha256 962e6c8f1ce4bcb4...), the tables Wine's
// dlls/kernelbase/locale.c load_sortdefault_nls reads:
// - nls_casemap.bin: its default case map (the casemaps section's first 13870 bytes: two words
//   of header, the uppercase table, then the lowercase table, l_intl.nls format);
// - nls_ctype.bin: its ctypes section (bytes 1549304..1559120): CT_CTYPE1/2/3 of every UTF-16
//   unit.
// provenance-begin: wine-data nls/sortdefault.nls (the case map and ctype tables, nls_casemap.bin and nls_ctype.bin) (LGPL-2.1-or-later)
static CASEMAP: &[u8] = include_bytes!("nls_casemap.bin");
static CTYPE: &[u8] = include_bytes!("nls_ctype.bin");
// provenance-end

/// Word `i` of a table (0 past its end: the tables are complete, so never in practice).
fn word(t: &[u8], i: usize) -> u16 {
    let at = i.wrapping_mul(2);
    match t.get(at..at.wrapping_add(2)) {
        Some(&[a, b]) => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

pub const CT_CTYPE1: u32 = 1;
pub const CT_CTYPE2: u32 = 2;
pub const CT_CTYPE3: u32 = 4;
pub const C1_PUNCT: u16 = 0x10;
pub const C3_SYMBOL: u16 = 0x8;

/// The CT_CTYPE1/2/3 bits of a UTF-16 unit. Wine: dlls/kernelbase/locale.c get_char_type.
/// (Wrapping arithmetic: the table offsets are small; an index past the table reads 0.)
pub fn char_type(ty: u32, ch: u16) -> u16 {
    let idx = (word(CTYPE, 1) as usize).wrapping_add(2); // (BYTE *)ctype + ctype[1] + 2
    let byte = |i: usize| CTYPE.get(idx.wrapping_add(i)).copied().unwrap_or(0) as usize;
    let word_at = |i: usize| byte(i) | byte(i.wrapping_add(1)) << 8;
    let c = ch as usize;
    let p = word_at((c >> 8) << 1);
    let p = word_at(p.wrapping_add(((c >> 4) & 0xf) << 1)).wrapping_add(c & 0xf);
    let entry = byte(p).wrapping_mul(3).wrapping_add((ty >> 1) as usize);
    word(CTYPE, entry.wrapping_add(2))
}

/// The default case map's upper- or lowercase table (word offsets into CASEMAP). Wine:
/// lcmap_string's `case_table = sort.casemap + 2 + (LCMAP_LOWERCASE ? casemap[1] : 0)`.
fn case_table(lower: bool) -> usize {
    if lower {
        (word(CASEMAP, 1) as usize).wrapping_add(2)
    } else {
        2
    }
}

/// RtlUpcaseUnicodeChar: `ch` through the upper-case table (l_intl.nls's, nls_casemap.bin).
pub(crate) fn upcase_unit(ch: u16) -> u16 {
    casemap(case_table(false), ch)
}

/// Wine: dlls/kernelbase/locale.c casemap.
fn casemap(table: usize, ch: u16) -> u16 {
    let t = |i: usize| word(CASEMAP, table.wrapping_add(i)) as usize;
    let c = ch as usize;
    let d = t(t(t(c >> 8).wrapping_add((c >> 4) & 0xf)).wrapping_add(c & 0xf));
    ch.wrapping_add(d as u16)
}

/// One UTF-16 unit through the default case map, as LCMapStringW's LCMAP_LOWERCASE (`lower`)
/// or LCMAP_UPPERCASE maps it (CharLowerBuffA/CharUpperBuffA in user32).
pub(crate) fn case_map(ch: u16, lower: bool) -> u16 {
    casemap(case_table(lower), ch)
}

/// Wine: dlls/kernelbase/locale.c casemap_high (a surrogate pair's code point, mapped; the
/// caller passes a high and a low surrogate).
fn casemap_high(table: usize, high: u16, low: u16) -> u32 {
    let t = |i: usize| word(CASEMAP, table.wrapping_add(i)) as usize;
    let (h, l) = (
        high.wrapping_sub(0xd800) as usize,
        low.wrapping_sub(0xdc00) as u32,
    );
    let off = t(t(h.wrapping_add(256)).wrapping_add((low as usize >> 5) & 0x1f))
        .wrapping_add((low as usize & 0x1f) << 1);
    let delta = t(off) as u32 | (t(off.wrapping_add(1)) as u32) << 16;
    (0x10000u32 | (h as u32) << 10 | l).wrapping_add(delta)
}

/// Wine: dlls/kernelbase/locale.c casemap_string, for a table with high planes (the default
/// one): the whole mapped string (the caller stores what fits).
fn casemap_string(table: usize, src: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(src.len());
    let mut it = src.iter().copied().peekable();
    while let Some(c) = it.next() {
        let low = it.peek().copied().filter(|h| (0xdc00..0xe000).contains(h));
        match low {
            Some(l) if (0xd800..0xdc00).contains(&c) => {
                it.next();
                let ch = casemap_high(table, c, l);
                if let Some(ch) = ch.checked_sub(0x10000) {
                    out.push(0xd800 | (ch >> 10) as u16);
                    out.push(0xdc00 | (ch & 0x3ff) as u16);
                } else {
                    out.push(ch as u16);
                }
            }
            _ => out.push(casemap(table, c)),
        }
    }
    out
}

/// The UTF-16 string at `addr`: `count` units, or to its terminator and the terminator with it
/// when `count` is -1 (as Wine's `lstrlenW(src) + 1`). None if it isn't guest memory.
fn read_units(ctx: &Context, addr: u32, count: i32) -> Option<Vec<u16>> {
    let n = if count < 0 {
        let mut n = 0u32;
        loop {
            let b = crate::guest::bytes(&ctx.memory, addr.checked_add(n.checked_mul(2)?)?, 2)?;
            n = n.checked_add(1)?;
            if b == [0, 0] {
                break n;
            }
        }
    } else {
        count as u32
    };
    let b = crate::guest::bytes(&ctx.memory, addr, (n as usize).checked_mul(2)?)?;
    Some(
        b.chunks_exact(2)
            .map(|c| match c {
                &[x, y] => u16::from_le_bytes([x, y]),
                _ => 0, // (chunks_exact(2): never)
            })
            .collect(),
    )
}

fn write_units(ctx: &mut Context, addr: u32, units: &[u16]) -> bool {
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &bytes)
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_FLAGS: u32 = 1004;

/// GetStringTypeW. Wine: dlls/kernelbase/locale.c GetStringTypeW: no source or a type other
/// than CT_CTYPE1/2/3 is ERROR_INVALID_PARAMETER; a count of -1 is the string and its
/// terminator.
#[win32_derive::dllexport]
pub fn GetStringTypeW(
    ctx: &mut Context,
    dwInfoType: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if lpSrcStr.addr == 0 || !matches!(dwInfoType, CT_CTYPE1 | CT_CTYPE2 | CT_CTYPE3) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // (Wine loops `while (count--)`: a count below -1 would run off the end of memory; here it
    // classifies nothing.)
    let count = if cchSrc < -1 { 0 } else { cchSrc };
    let Some(src) = read_units(ctx, lpSrcStr.addr, count) else {
        crate::guest::bad_pointer("GetStringTypeW", lpSrcStr.addr);
        return false;
    };
    let types: Vec<u16> = src.iter().map(|&c| char_type(dwInfoType, c)).collect();
    if !write_units(ctx, lpCharType.addr, &types) {
        crate::guest::bad_pointer("GetStringTypeW", lpCharType.addr);
        return false;
    }
    true
}

/// GetStringTypeA. Wine: dlls/kernelbase/locale.c GetStringTypeA: the string converted from the
/// locale's code page (Windows-1252 here, single-byte: as many units as bytes), then
/// GetStringTypeW's types.
#[win32_derive::dllexport]
pub fn GetStringTypeA(
    ctx: &mut Context,
    _Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if !matches!(dwInfoType, CT_CTYPE1 | CT_CTYPE2 | CT_CTYPE3) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if lpSrcStr.addr == 0 {
        // Wine's strlen(NULL) faults for a count of -1; for any other count its conversion
        // fails (0 units) and GetStringTypeW of its empty buffer succeeds, storing nothing.
        if cchSrc < 0 {
            crate::guest::bad_pointer("GetStringTypeA", 0);
            return false;
        }
        return true;
    }
    let src: Vec<u8> = if cchSrc < 0 {
        let mut v = ctx.memory.read_cstr(lpSrcStr.addr).to_vec();
        v.push(0);
        v
    } else {
        match crate::guest::bytes(&ctx.memory, lpSrcStr.addr, cchSrc as usize) {
            Some(b) => b.to_vec(),
            None => {
                crate::guest::bad_pointer("GetStringTypeA", lpSrcStr.addr);
                return false;
            }
        }
    };
    let types: Vec<u16> = src
        .iter()
        .map(|&b| char_type(dwInfoType, cp1252_to_unicode(b)))
        .collect();
    if !write_units(ctx, lpCharType.addr, &types) {
        crate::guest::bad_pointer("GetStringTypeA", lpCharType.addr);
        return false;
    }
    true
}

pub const LCMAP_LOWERCASE: u32 = 0x100;
pub const LCMAP_UPPERCASE: u32 = 0x200;
pub const LCMAP_TITLECASE: u32 = 0x300;
pub const LCMAP_SORTKEY: u32 = 0x400;
pub const LCMAP_BYTEREV: u32 = 0x800;
pub const LCMAP_HASH: u32 = 0x40000;
pub const LCMAP_LINGUISTIC_CASING: u32 = 0x100_0000;
pub const LCMAP_SORTHANDLE: u32 = 0x2000_0000;
pub const NORM_IGNORENONSPACE: u32 = 0x2;
pub const NORM_IGNORESYMBOLS: u32 = 0x4;
pub const SORT_STRINGSORT: u32 = 0x1000;
const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;

/// Wine: dlls/kernelbase/locale.c map_remove_ignored: NORM_IGNORESYMBOLS drops punctuation
/// and symbols, NORM_IGNORENONSPACE nonspacing marks (nonspace_ignored). Wine also strips the
/// marks of precomposed characters through its decomposition tables, which winapi doesn't
/// carry: such a character (U+00C0 up) is kept whole, and counted as faked.
fn map_remove_ignored(flags: u32, src: &[u16]) -> Vec<u16> {
    const C2_OTHERNEUTRAL: u16 = 0xb;
    const C3_NONSPACING: u16 = 0x1;
    const C3_DIACRITIC: u16 = 0x2;
    let nonspace_ignored = |c: u16| {
        char_type(CT_CTYPE2, c) == C2_OTHERNEUTRAL
            && char_type(CT_CTYPE3, c) & (C3_NONSPACING | C3_DIACRITIC) != 0
    };
    let mut out = Vec::with_capacity(src.len());
    for &c in src {
        if flags & NORM_IGNORESYMBOLS != 0
            && (char_type(CT_CTYPE1, c) & C1_PUNCT != 0 || char_type(CT_CTYPE3, c) & C3_SYMBOL != 0)
        {
            continue;
        }
        if flags & NORM_IGNORENONSPACE != 0 {
            if nonspace_ignored(c) {
                continue;
            }
            if c >= 0xc0 && char_type(CT_CTYPE1, c) & 0x100 != 0 {
                crate::faked::faked!(
                    "kernel32",
                    "LCMapString/CompareString NORM_IGNORENONSPACE: a precomposed letter keeps its diacritic (no decomposition tables)"
                );
            }
        }
        out.push(c);
    }
    out
}

/// `s` uppercased as LCMapStringW(LCMAP_UPPERCASE) does (user32's CharUpperA).
pub(crate) fn uppercase_w(s: &[u16]) -> Vec<u16> {
    casemap_string(case_table(false), s)
}

/// What LCMapStringW gives for `src` (no SORTKEY): Ok((units, count)) where `count` is the
/// return value and `units` what is stored (the caller stores at most `dstlen` of them and
/// fails with ERROR_INSUFFICIENT_BUFFER when `dstlen` is non-zero and less than `count`).
/// Wine: dlls/kernelbase/locale.c lcmap_string.
fn lcmap_string(flags: u32, src: &[u16], dstlen: usize) -> Result<(Vec<u16>, usize), u32> {
    let mut table = None;
    if flags & (LCMAP_LOWERCASE | LCMAP_UPPERCASE) != 0 {
        if flags & LCMAP_TITLECASE == LCMAP_TITLECASE {
            return Err(ERROR_INVALID_FLAGS); // (Wine: FIXME)
        }
        // LCMAP_LINGUISTIC_CASING picks the locale's linguistic table: en-US's is the default.
        table = Some(case_table(flags & LCMAP_LOWERCASE != 0));
    }
    let rest =
        flags & !(LCMAP_BYTEREV | LCMAP_LOWERCASE | LCMAP_UPPERCASE | LCMAP_LINGUISTIC_CASING);
    let mut out = match rest {
        0 if table.is_some() => casemap_string(table.take().unwrap_or(0), src),
        0 if flags & LCMAP_BYTEREV != 0 => {
            // Wine copies min(srclen, dstlen) and returns that (0 for a size query).
            let out: Vec<u16> = src.iter().take(dstlen).map(|c| c.swap_bytes()).collect();
            let n = out.len();
            return Ok((out, n));
        }
        r if r != 0 && r & !(NORM_IGNORENONSPACE | NORM_IGNORESYMBOLS) == 0 => {
            // Wine: map_remove_ignored, which takes no other flag but LCMAP_BYTEREV.
            if flags & !(NORM_IGNORENONSPACE | NORM_IGNORESYMBOLS | LCMAP_BYTEREV) != 0 {
                return Err(ERROR_INVALID_FLAGS);
            }
            map_remove_ignored(flags, src)
        }
        // LCMAP_HIRAGANA, _KATAKANA, either with _HALFWIDTH or _FULLWIDTH, those alone, and
        // _SIMPLIFIED/_TRADITIONAL_CHINESE: Wine maps through its charmaps (locale.nls), which
        // winapi doesn't carry.
        0x10_0000 | 0x20_0000 | 0x40_0000 | 0x50_0000 | 0x60_0000 | 0x80_0000 | 0x90_0000
        | 0xa0_0000 | 0x200_0000 | 0x400_0000 => {
            return Err(crate::unimplemented_call!(
                "LCMapStringW(kana, width or Chinese mapping)",
                120u32,
                flags
            ));
        }
        _ => return Err(ERROR_INVALID_FLAGS),
    };
    if let Some(t) = table {
        out = casemap_string(t, &out);
    }
    if flags & LCMAP_BYTEREV != 0 {
        for c in out.iter_mut() {
            *c = c.swap_bytes();
        }
    }
    let n = out.len();
    Ok((out, n))
}

/// Store an LCMapString result: the size for a size query (`dstlen` 0), else what fits, and
/// ERROR_INSUFFICIENT_BUFFER when it doesn't all fit. Wine: the end of lcmap_string.
fn lcmap_store(ctx: &mut Context, dst: u32, dstlen: usize, out: &[u16], count: usize) -> i32 {
    if dstlen == 0 {
        return count as i32;
    }
    let n = out.len().min(dstlen);
    if !write_units(ctx, dst, out.get(..n).unwrap_or(out)) {
        crate::guest::bad_pointer("LCMapStringW", dst);
        return 0;
    }
    if dstlen < count {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    count as i32
}

/// LCMapStringW. Wine: dlls/kernelbase/locale.c LCMapStringW and LCMapStringEx: no source, a
/// source length of 0 or a negative destination length is ERROR_INVALID_PARAMETER; mapping in
/// place takes only LCMAP_LOWERCASE/UPPERCASE (ERROR_INVALID_FLAGS); LCMAP_HASH and
/// LCMAP_SORTHANDLE return 0 (unsupported in Wine too).
#[win32_derive::dllexport]
pub fn LCMapStringW(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpDestStr: Ptr<u16>,
    cchDest: i32,
) -> i32 {
    if lpSrcStr.addr == 0 || cchSrc == 0 || cchDest < 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(src) = read_units(ctx, lpSrcStr.addr, cchSrc.max(-1)) else {
        crate::guest::bad_pointer("LCMapStringW", lpSrcStr.addr);
        return 0;
    };
    let flags = dwMapFlags & !LOCALE_USE_CP_ACP;
    if lpSrcStr.addr == lpDestStr.addr && flags & !(LCMAP_LOWERCASE | LCMAP_UPPERCASE) != 0 {
        super::set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    if flags & (LCMAP_HASH | LCMAP_SORTHANDLE) != 0 {
        return 0; // Wine: FIXME, not supported
    }
    if flags & LCMAP_SORTKEY != 0 {
        // Wine builds the key from sortdefault.nls' sort keys (get_sortkey), which winapi
        // doesn't carry.
        return crate::unimplemented_call!("LCMapStringW(LCMAP_SORTKEY)", 0, flags);
    }
    match lcmap_string(flags, &src, cchDest as usize) {
        Ok((out, count)) => lcmap_store(ctx, lpDestStr.addr, cchDest as usize, &out, count),
        Err(e) => {
            if e != 120 {
                super::set_last_error(e);
            }
            0
        }
    }
}

/// LCMapStringA. Wine: dlls/kernelbase/locale.c LCMapStringA: the string converted from the
/// locale's code page (Windows-1252 here), mapped as LCMapStringW maps it, and converted back;
/// SORT_STRINGSORT without LCMAP_SORTKEY is ERROR_INVALID_FLAGS.
#[win32_derive::dllexport]
pub fn LCMapStringA(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpDestStr: Ptr<u8>,
    cchDest: i32,
) -> i32 {
    if lpSrcStr.addr == 0 || cchSrc == 0 || cchDest < 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let src: Vec<u16> = if cchSrc < 0 {
        let mut v: Vec<u16> = ctx
            .memory
            .read_cstr(lpSrcStr.addr)
            .iter()
            .map(|&b| cp1252_to_unicode(b))
            .collect();
        v.push(0);
        v
    } else {
        match crate::guest::bytes(&ctx.memory, lpSrcStr.addr, cchSrc as usize) {
            Some(b) => b.iter().map(|&b| cp1252_to_unicode(b)).collect(),
            None => {
                crate::guest::bad_pointer("LCMapStringA", lpSrcStr.addr);
                return 0;
            }
        }
    };
    let flags = dwMapFlags & !LOCALE_USE_CP_ACP;
    if flags & LCMAP_SORTKEY != 0 {
        if lpSrcStr.addr == lpDestStr.addr {
            super::set_last_error(ERROR_INVALID_FLAGS);
            return 0;
        }
        return crate::unimplemented_call!("LCMapStringA(LCMAP_SORTKEY)", 0, flags);
    }
    if flags & SORT_STRINGSORT != 0 {
        super::set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    // (LCMapStringW's in-place check sees Wine's converted copy, never the destination.)
    if flags & (LCMAP_HASH | LCMAP_SORTHANDLE) != 0 {
        return 0;
    }
    let mapped = match lcmap_string(flags, &src, usize::MAX) {
        Ok((out, _)) => out,
        Err(e) => {
            if e != 120 {
                super::set_last_error(e);
            }
            return 0;
        }
    };
    if mapped.is_empty() {
        return 0; // (Wine: dstlenW 0 is a failure)
    }
    // WideCharToMultiByte(CP_ACP, 0, dstW, dstlenW, dst, dstlen, NULL, NULL).
    let out: Vec<u8> = mapped
        .iter()
        .map(|&u| unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    if cchDest == 0 {
        return out.len() as i32;
    }
    let n = out.len().min(cchDest as usize);
    if !crate::guest::write_bytes(
        &mut ctx.memory,
        lpDestStr.addr,
        out.get(..n).unwrap_or(&out),
    ) {
        crate::guest::bad_pointer("LCMapStringA", lpDestStr.addr);
        return 0;
    }
    if n < out.len() {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    n as i32
}

/// Windows-1252's 0x80..0x9f (elsewhere it matches Latin-1); 0 = undefined.
const CP1252_HIGH: [u16; 32] = [
    0x20ac, 0, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017d, 0, 0, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc,
    0x2122, 0x0161, 0x203a, 0x0153, 0, 0x017e, 0x0178,
];

const CP_UTF8: u32 = 65001;

pub fn cp1252_to_unicode(b: u8) -> u16 {
    match b {
        0x80..=0x9f => match CP1252_HIGH[(b - 0x80) as usize] {
            0 => b as u16,
            u => u,
        },
        _ => b as u16,
    }
}

pub fn unicode_to_cp1252(u: u16) -> Option<u8> {
    match u {
        0..=0x7f | 0xa0..=0xff => Some(u as u8),
        // The five bytes 1252 leaves undefined (0x81, 0x8d, 0x8f, 0x90, 0x9d) are U+0081...
        // both ways in Windows' table (cp1252_to_unicode).
        0x80..=0x9f if CP1252_HIGH.get(usize::from(u.wrapping_sub(0x80))) == Some(&0) => {
            Some(u as u8)
        }
        _ => CP1252_HIGH
            .iter()
            .position(|&c| c == u && c != 0)
            .map(|i| 0x80 + i as u8),
    }
}

/// MultiByteToWideChar's conversion of `src` from `code_page` (already resolved by
/// thread_code_page), for callers in other DLLs: gdi32's "A" text functions convert through the
/// DC font's code page (Wine: dlls/gdi32/text.c text_mbtowc).
// Wine: dlls/kernelbase/locale.c MultiByteToWideChar (mbstowcs_sbcs, mbstowcs_dbcs, utf8)
pub(crate) fn mb_to_unicode(code_page: u32, flags: u32, src: &[u8]) -> Vec<u16> {
    if code_page == CP_UTF8 {
        String::from_utf8_lossy(src).encode_utf16().collect()
    } else if let Some(default) = dbcs_default(code_page) {
        dbcs_to_unicode(code_page, default, src)
    } else {
        // Wine: dlls/kernelbase/locale.c mbstowcs_sbcs (MB_USEGLYPHCHARS: the glyph table, which
        // only 437 of ours has).
        let cp = Sbcs::of(code_page);
        let glyphs = flags & MB_USEGLYPHCHARS != 0;
        src.iter().map(|&b| cp.to_unicode(b, glyphs)).collect()
    }
}

/// WideCharToMultiByte's conversion of `src` into `code_page` (resolved), without flags or a
/// default character: for gdi32's "A" results (GetCharacterPlacementA's lpOutString).
// Wine: dlls/kernelbase/locale.c WideCharToMultiByte (wcstombs_sbcs, wcstombs_dbcs, utf8)
pub(crate) fn unicode_to_mb(code_page: u32, src: &[u16]) -> Vec<u8> {
    if code_page == CP_UTF8 {
        String::from_utf16_lossy(src).into_bytes()
    } else if dbcs_default(code_page).is_some() {
        let mut used = false;
        unicode_to_dbcs(src, b'?', &mut used)
    } else {
        let cp = Sbcs::of(code_page);
        src.iter().map(|&u| cp.table(u)).collect()
    }
}

/// WideCharToMultiByte of one character into `code_page` (resolved), without flags or a default
/// character: its bytes; None for a CP_SYMBOL character without a byte (the call fails there).
// Wine: dlls/kernelbase/locale.c WideCharToMultiByte (wcstombs_cpsymbol and the others)
pub(crate) fn unicode_char_to_mb(code_page: u32, u: u16) -> Option<Vec<u8>> {
    if code_page == CP_SYMBOL {
        return symbol_byte(u).map(|b| vec![b]);
    }
    Some(unicode_to_mb(code_page, &[u]))
}

/// Whether `b` is a lead byte of double-byte `code_page` (resolved; IsDBCSLeadByteEx).
pub(crate) fn is_lead_byte(code_page: u32, b: u8) -> bool {
    super::dbcs::lead_byte_ranges(code_page)
        .unwrap_or(&[])
        .iter()
        .any(|&(lo, hi)| (lo..=hi).contains(&b))
}

/// Convert between the ANSI code page (Windows-1252, or UTF-8 when asked for) and UTF-16.
/// Lengths of -1 mean "nul-terminated, including the nul"; a destination size of 0 asks for
/// the size needed.
// Wine: dlls/kernelbase/locale.c MultiByteToWideChar (mbstowcs_sbcs)
#[win32_derive::dllexport]
pub fn MultiByteToWideChar(
    ctx: &mut Context,
    CodePage: u32,
    dwFlags: u32, /* MULTI_BYTE_TO_WIDE_CHAR_FLAGS */
    lpMultiByteStr: Ptr<u8>,
    cbMultiByte: i32,
    lpWideCharStr: Ptr<u16>,
    cchWideChar: i32,
) -> i32 {
    let CodePage = thread_code_page(ctx, CodePage);
    // Wine: dlls/kernelbase/locale.c MultiByteToWideChar: no source, a zero source length, a
    // destination size without a destination or a negative one is ERROR_INVALID_PARAMETER.
    if lpMultiByteStr.addr == 0
        || cbMultiByte == 0
        || (lpWideCharStr.addr == 0 && cchWideChar != 0)
        || cchWideChar < 0
    {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let src: Vec<u8> = match cbMultiByte {
        n if n < 0 => {
            let mut v = ctx.memory.read_cstr(lpMultiByteStr.addr).to_vec();
            v.push(0);
            v
        }
        // Wine reads srclen bytes (a bad pointer faults: guest::bad_pointer).
        n => match crate::guest::bytes(&ctx.memory, lpMultiByteStr.addr, n as usize) {
            Some(b) => b.to_vec(),
            None => {
                crate::guest::bad_pointer("MultiByteToWideChar", lpMultiByteStr.addr);
                return 0;
            }
        },
    };
    // Wine: dlls/kernelbase/locale.c mbstowcs_cpsymbol (no flags).
    if CodePage == CP_SYMBOL && dwFlags != 0 {
        super::set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    // Wine: dlls/kernelbase/locale.c MultiByteToWideChar: CP_UTF7 (mbstowcs_utf7); any other
    // code page without a table is ERROR_INVALID_PARAMETER, then flags other than
    // MB_PRECOMPOSED/MB_COMPOSITE/MB_USEGLYPHCHARS/MB_ERR_INVALID_CHARS are ERROR_INVALID_FLAGS.
    if CodePage == CP_UTF7 {
        let c = super::codepage_wine::mbstowcs_utf7(dwFlags, &src, cchWideChar as usize);
        return store_converted_units(ctx, lpWideCharStr.addr, c);
    }
    if CodePage != CP_SYMBOL {
        if !has_code_page_table(CodePage) {
            super::set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        if dwFlags & !(MB_PRECOMPOSED | MB_COMPOSITE | MB_USEGLYPHCHARS | MB_ERR_INVALID_CHARS) != 0
        {
            super::set_last_error(ERROR_INVALID_FLAGS);
            return 0;
        }
        if dwFlags & MB_COMPOSITE != 0 {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "MultiByteToWideChar MB_COMPOSITE: precomposed characters aren't decomposed (mbstowcs_decompose)"
            );
        }
        if CodePage == 936 {
            let c = super::codepage_wine::mbstowcs_dbcs(
                super::codepage_wine::cp936(),
                dwFlags,
                &src,
                cchWideChar as usize,
            );
            return store_converted_units(ctx, lpWideCharStr.addr, c);
        }
    }
    let out = mb_to_unicode(CodePage, dwFlags, &src);
    if cchWideChar == 0 {
        return out.len() as i32;
    }
    // A buffer that is too small is filled before the call fails, as on Windows.
    let n = out.len().min(cchWideChar as usize);
    for (i, u) in out[..n].iter().enumerate() {
        ctx.memory
            .write::<u16>(lpWideCharStr.addr + 2 * i as u32, *u);
    }
    if n < out.len() {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    n as i32
}
// Wine: dlls/kernelbase/locale.c WideCharToMultiByte (wcstombs_sbcs, wcstombs_sbcs_slow)
#[win32_derive::dllexport]
pub fn WideCharToMultiByte(
    ctx: &mut Context,
    CodePage: u32,
    dwFlags: u32,
    lpWideCharStr: Ptr<u16>,
    cchWideChar: i32,
    lpMultiByteStr: Ptr<u8>,
    cbMultiByte: i32,
    lpDefaultChar: Ptr<u8>,
    lpUsedDefaultChar: Ptr<bool>,
) -> i32 {
    let CodePage = thread_code_page(ctx, CodePage);
    // Wine: dlls/kernelbase/locale.c WideCharToMultiByte: no source, a zero source length, a
    // destination size without a destination or a negative one is ERROR_INVALID_PARAMETER.
    if lpWideCharStr.addr == 0
        || cchWideChar == 0
        || (lpMultiByteStr.addr == 0 && cbMultiByte != 0)
        || cbMultiByte < 0
    {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let src: Vec<u16> = match cchWideChar {
        n if n < 0 => {
            let mut v = ctx.memory.read_wstr(lpWideCharStr.addr).into_vec();
            v.push(0);
            v
        }
        n => (0..n as u32)
            .map(|i| ctx.memory.read::<u16>(lpWideCharStr.addr + 2 * i))
            .collect(),
    };
    let default = if lpDefaultChar.addr != 0 {
        ctx.memory.read::<u8>(lpDefaultChar.addr)
    } else {
        b'?'
    };
    let mut used_default = false;
    // Wine: dlls/kernelbase/locale.c wcstombs_cpsymbol: no flags, no default character or
    // used flag; a size query is the source length, unchecked; else the characters that fit
    // are stored one at a time and one without a byte fails the call there.
    if CodePage == CP_SYMBOL {
        let err = if dwFlags != 0 {
            ERROR_INVALID_FLAGS
        } else if lpDefaultChar.addr != 0 || lpUsedDefaultChar.addr != 0 {
            ERROR_INVALID_PARAMETER
        } else {
            0
        };
        if err != 0 {
            super::set_last_error(err);
            return 0;
        }
        if cbMultiByte == 0 {
            return src.len() as i32;
        }
        let room = src.len().min(cbMultiByte as usize);
        let fit = src.get(..room).unwrap_or_default();
        let out: Vec<u8> = fit.iter().map_while(|&u| symbol_byte(u)).collect();
        if !crate::guest::write_bytes(&mut ctx.memory, lpMultiByteStr.addr, &out) {
            crate::guest::bad_pointer("WideCharToMultiByte", lpMultiByteStr.addr);
            return 0;
        }
        if out.len() < room {
            super::set_last_error(1113); // ERROR_NO_UNICODE_TRANSLATION
            return 0;
        }
        if room < src.len() {
            super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
            return 0;
        }
        return room as i32;
    }
    // Wine: dlls/kernelbase/locale.c WideCharToMultiByte: CP_UTF7 (wcstombs_utf7); any other
    // code page without a table is ERROR_INVALID_PARAMETER, then flags other than
    // WC_DISCARDNS/WC_SEPCHARS/WC_DEFAULTCHAR/WC_ERR_INVALID_CHARS/WC_COMPOSITECHECK/
    // WC_NO_BEST_FIT_CHARS are ERROR_INVALID_FLAGS.
    if CodePage == CP_UTF7 {
        let c = super::codepage_wine::wcstombs_utf7(
            dwFlags,
            &src,
            cbMultiByte as usize,
            lpDefaultChar.addr != 0,
            lpUsedDefaultChar.addr != 0,
        );
        return store_converted_bytes(ctx, lpMultiByteStr.addr, c);
    }
    if !has_code_page_table(CodePage) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if dwFlags
        & !(WC_DISCARDNS
            | WC_SEPCHARS
            | WC_DEFAULTCHAR
            | WC_ERR_INVALID_CHARS
            | WC_COMPOSITECHECK
            | WC_NO_BEST_FIT_CHARS)
        != 0
    {
        super::set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    if CodePage == 936 {
        // Wine: dlls/kernelbase/locale.c wcstombs_codepage: the slow path when there are flags,
        // a default character or a used-default flag. A default character is read as two bytes
        // (a second nonzero one makes it a double-byte character).
        if dwFlags & WC_COMPOSITECHECK != 0 {
            composite_check_faked();
        }
        let defchar = (lpDefaultChar.addr != 0).then(|| {
            [
                ctx.memory.read::<u8>(lpDefaultChar.addr),
                ctx.memory.read::<u8>(lpDefaultChar.addr.wrapping_add(1)),
            ]
        });
        let slow = dwFlags != 0 || lpDefaultChar.addr != 0 || lpUsedDefaultChar.addr != 0;
        let c = super::codepage_wine::wcstombs_dbcs(
            super::codepage_wine::cp936(),
            dwFlags,
            &src,
            cbMultiByte as usize,
            defchar,
            slow,
            &mut used_default,
        );
        if lpUsedDefaultChar.addr != 0 {
            ctx.memory
                .write::<u32>(lpUsedDefaultChar.addr, used_default as u32);
        }
        return store_converted_bytes(ctx, lpMultiByteStr.addr, c);
    }
    // The converted bytes, each with whether its character took the default character: when
    // the buffer runs out, the used-default flag covers only the characters converted (Wine:
    // wcstombs_sbcs_slow's loop stops at the end of the buffer). These code pages write one
    // byte per character (UTF-8 never takes the default character here).
    let (out, used_at): (Vec<u8>, Vec<bool>) = if CodePage == CP_UTF8 {
        let out = String::from_utf16_lossy(&src).into_bytes();
        let used_at = vec![false; out.len()];
        (out, used_at)
    } else if dbcs_default(CodePage).is_some() {
        src.iter()
            .map(|&u| {
                let mut used = false;
                let b = unicode_to_dbcs(&[u], default, &mut used);
                (b.first().copied().unwrap_or(default), used)
            })
            .unzip()
    } else {
        if dwFlags & WC_COMPOSITECHECK != 0 {
            composite_check_faked();
        }
        // Wine: dlls/kernelbase/locale.c wcstombs_sbcs (the WideCharTable: the character's
        // own byte, else its best fit, else '?'), and wcstombs_sbcs_slow when there are flags,
        // a default character or a used-default flag: a mapping is kept unless it is a best
        // fit with WC_NO_BEST_FIT_CHARS, or '?' for a character that isn't '?'
        // (is_valid_sbcs_mapping); the others become the default character.
        let cp = Sbcs::of(CodePage);
        let slow = dwFlags != 0 || lpDefaultChar.addr != 0 || lpUsedDefaultChar.addr != 0;
        src.iter()
            .map(|&u| {
                let b = cp.table(u);
                if !slow {
                    return (b, false);
                }
                let checked = dwFlags & WC_NO_BEST_FIT_CHARS != 0 || b == b'?';
                if checked && cp.to_unicode(b, false) != u {
                    (default, true)
                } else {
                    (b, false)
                }
            })
            .unzip()
    };
    let n = if cbMultiByte == 0 {
        out.len()
    } else {
        out.len().min(cbMultiByte as usize)
    };
    used_default = used_at.get(..n).unwrap_or_default().contains(&true);
    if lpUsedDefaultChar.addr != 0 {
        ctx.memory
            .write::<u32>(lpUsedDefaultChar.addr, used_default as u32);
    }
    if cbMultiByte == 0 {
        return out.len() as i32;
    }
    // A buffer that is too small is filled before the call fails, as on Windows. MSVCRT's
    // _wtol relies on it: it converts into a 20-byte buffer and parses what is there, so
    // _wtoi("11]=...") (a longer string) must still give 11.
    // Wine stores into dst (a bad pointer faults: guest::bad_pointer).
    let Some(prefix) = out.get(..n) else { return 0 }; // (n <= out.len())
    if !crate::guest::write_bytes(&mut ctx.memory, lpMultiByteStr.addr, prefix) {
        crate::guest::bad_pointer("WideCharToMultiByte", lpMultiByteStr.addr);
        return 0;
    }
    if n < out.len() {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    n as i32
}
/// The Unicode default character of a double-byte code page kernel32 knows the header of (932,
/// 936: cp_table), None for the others.
fn dbcs_default(code_page: u32) -> Option<u16> {
    match code_page {
        932 => Some(0x30fb),
        936 => Some(0x3f),
        _ => None,
    }
}

/// MultiByteToWideChar of a double-byte code page whose tables kernel32 doesn't carry (932, 936:
/// 163 KB and 197 KB in Wine's nls/c_932.nls and c_936.nls). Wine: dlls/kernelbase/locale.c
/// mbstowcs_dbcs: a lead byte and the byte after it are one character. ASCII is exact and the
/// character count is Wine's; every other character becomes the code page's default character
/// (Wine maps it through the table: 932's 0x82 0xa0 is U+3042), marked faked.
/// MultiByteToWideChar and WideCharToMultiByte themselves convert 936 through its table
/// (codepage_wine::cp936); this is the path for 932 and for other DLLs' callers (mb_to_unicode).
fn dbcs_to_unicode(code_page: u32, default: u16, src: &[u8]) -> Vec<u16> {
    let ranges = super::dbcs::lead_byte_ranges(code_page).unwrap_or(&[]);
    let is_lead = |b: u8| ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&b));
    let mut out = Vec::with_capacity(src.len());
    let mut it = src.iter().copied().peekable();
    while let Some(b) = it.next() {
        if b < 0x80 {
            out.push(u16::from(b));
            continue;
        }
        dbcs_faked();
        if is_lead(b) && it.peek().is_some() {
            it.next();
        }
        out.push(default);
    }
    out
}

/// WideCharToMultiByte of a double-byte code page whose tables kernel32 doesn't carry: ASCII is
/// exact, every other character becomes the default character (Wine writes its one or two bytes
/// from the table), marked faked.
fn unicode_to_dbcs(src: &[u16], default: u8, used_default: &mut bool) -> Vec<u8> {
    src.iter()
        .map(|&u| {
            if u < 0x80 {
                u as u8
            } else {
                dbcs_faked();
                *used_default = true;
                default
            }
        })
        .collect()
}

fn dbcs_faked() {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "MultiByteToWideChar/WideCharToMultiByte: code pages 932 and 936 carry no conversion tables: a non-ASCII character converts to the default character"
    );
}

fn composite_check_faked() {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "WideCharToMultiByte WC_COMPOSITECHECK: a base character and a combining mark aren't composed first"
    );
}

/// Whether Windows has a table for `code_page` (resolved by thread_code_page): CP_ACP, CP_OEMCP,
/// CP_MACCP, UTF-7, UTF-8 and the code pages Wine 12.0-rc1 ships an nls/c_<cp>.nls for (the
/// ones get_codepage_table loads; the rest are ERROR_INVALID_PARAMETER). Most of them convert
/// here as Windows-1252 (Sbcs::of, logged).
fn has_code_page_table(code_page: u32) -> bool {
    const WINE_NLS: [u32; 70] = [
        37, 437, 500, 708, 720, 737, 775, 850, 852, 855, 857, 860, 861, 862, 863, 864, 865, 866,
        869, 874, 875, 932, 936, 949, 950, 1026, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257,
        1258, 1361, 10000, 10001, 10002, 10003, 10004, 10005, 10006, 10007, 10008, 10010, 10017,
        10021, 10029, 10079, 10081, 10082, 20127, 20866, 20932, 20949, 21866, 28591, 28592, 28593,
        28594, 28595, 28596, 28597, 28598, 28599, 28603, 28605, CP_UTF7, CP_UTF8,
    ];
    let known = matches!(code_page, CP_ACP | CP_OEMCP | CP_MACCP) || WINE_NLS.contains(&code_page);
    if !known && code_page <= 0xffff {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "MultiByteToWideChar/WideCharToMultiByte: a code page Wine ships no table for is ERROR_INVALID_PARAMETER (Windows has more: EBCDIC 1047/1140-1149/20xxx, ISO-2022 5022x, GB18030 54936, ISCII 5700x)"
        );
    }
    known
}

/// Stores a codepage_wine conversion's units into the guest's `dst`; its count, or 0 with its
/// error set.
fn store_converted_units(
    ctx: &mut Context,
    dst: u32,
    c: super::codepage_wine::Converted<u16>,
) -> i32 {
    if !c.written.is_empty() && !write_units(ctx, dst, &c.written) {
        crate::guest::bad_pointer("MultiByteToWideChar", dst);
        return 0;
    }
    match c.result {
        Ok(n) => n,
        Err(e) => {
            super::set_last_error(e);
            0
        }
    }
}

/// Stores a codepage_wine conversion's bytes into the guest's `dst`; its count, or 0 with its
/// error set.
fn store_converted_bytes(
    ctx: &mut Context,
    dst: u32,
    c: super::codepage_wine::Converted<u8>,
) -> i32 {
    if !c.written.is_empty() && !crate::guest::write_bytes(&mut ctx.memory, dst, &c.written) {
        crate::guest::bad_pointer("WideCharToMultiByte", dst);
        return 0;
    }
    match c.result {
        Ok(n) => n,
        Err(e) => {
            super::set_last_error(e);
            0
        }
    }
}

const MB_PRECOMPOSED: u32 = 0x1;
const MB_COMPOSITE: u32 = 0x2;
const MB_ERR_INVALID_CHARS: u32 = 0x8;
const WC_DISCARDNS: u32 = 0x10;
const WC_SEPCHARS: u32 = 0x20;
const WC_DEFAULTCHAR: u32 = 0x40;
const WC_ERR_INVALID_CHARS: u32 = 0x80;
const MB_USEGLYPHCHARS: u32 = 0x4;
const WC_COMPOSITECHECK: u32 = 0x200;
const WC_NO_BEST_FIT_CHARS: u32 = 0x400;

/// WideCharToMultiByte(CP_OEMCP, 0, ..., `default`) of one character: code page 437's byte (its
/// best fit allowed), or `default` where 437 has none (the slow path's '?' check of
/// is_valid_sbcs_mapping). For user32's CharToOemBuffW.
pub(crate) fn unicode_to_oem(u: u16, default: u8) -> u8 {
    let cp = Sbcs::Cp437;
    let b = cp.table(u);
    if b == b'?' && cp.to_unicode(b, false) != u {
        default
    } else {
        b
    }
}

/// MultiByteToWideChar(CP_OEMCP, MB_PRECOMPOSED | MB_USEGLYPHCHARS, ...) of one byte. For
/// user32's OemToCharBuffW.
pub(crate) fn oem_to_unicode_glyphs(b: u8) -> u16 {
    Sbcs::Cp437.to_unicode(b, true)
}

/// MultiByteToWideChar(CP_OEMCP, 0, ...) of one byte: control characters stay what they are.
/// For user32's clipboard text.
pub(crate) fn oem_to_unicode(b: u8) -> u16 {
    Sbcs::Cp437.to_unicode(b, false)
}

/// A single-byte code page's tables (Wine: the CPTABLEINFO of nls/c_<cp>.nls): CP_OEMCP is 437,
/// CP_ACP Windows-1252; CP_SYMBOL has no table (Wine mbstowcs_cpsymbol / wcstombs_cpsymbol).
/// Any other code page is converted as Windows-1252, logged.
#[derive(Clone, Copy)]
enum Sbcs {
    Cp1252,
    Cp437,
    Cp1251,
    Symbol,
}

impl Sbcs {
    fn of(code_page: u32) -> Self {
        match code_page {
            CP_OEMCP | 437 => Sbcs::Cp437,
            1251 => Sbcs::Cp1251,
            CP_SYMBOL => Sbcs::Symbol,
            CP_ACP | 1252 => Sbcs::Cp1252,
            _ => {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "MultiByteToWideChar/WideCharToMultiByte: a code page without a table here (850, 10000, 125x but 1251/1252, UTF-7, ...) converts as Windows-1252"
                );
                Sbcs::Cp1252
            }
        }
    }

    /// MultiByteTable (with `glyphs`, the glyph table where the code page has one).
    fn to_unicode(self, b: u8, glyphs: bool) -> u16 {
        match self {
            Sbcs::Cp1252 => cp1252_to_unicode(b),
            // Wine: dlls/kernelbase/locale.c mbstowcs_cpsymbol
            Sbcs::Symbol if b < 0x20 => u16::from(b),
            Sbcs::Symbol => 0xf000 | u16::from(b),
            Sbcs::Cp1251 => match b.checked_sub(0x80) {
                Some(i) => super::cp1251::HIGH
                    .get(usize::from(i))
                    .copied()
                    .unwrap_or(0),
                None => u16::from(b),
            },
            Sbcs::Cp437 => {
                if glyphs && let Some(&(_, g)) = super::cp437::GLYPHS.iter().find(|&&(x, _)| x == b)
                {
                    return g;
                }
                match b.checked_sub(0x80) {
                    Some(i) => super::cp437::HIGH.get(usize::from(i)).copied().unwrap_or(0),
                    None => u16::from(b),
                }
            }
        }
    }

    /// WideCharTable: `u`'s own byte, else its best fit, else '?'.
    fn table(self, u: u16) -> u8 {
        match self {
            Sbcs::Cp1252 => super::unicode_to_cp1252_best_fit(u),
            // Wine: dlls/kernelbase/locale.c wcstombs_cpsymbol (no byte: '?' here; the
            // WideCharToMultiByte entry fails with ERROR_NO_UNICODE_TRANSLATION first).
            Sbcs::Symbol => symbol_byte(u).unwrap_or(b'?'),
            Sbcs::Cp1251 => table_from(&super::cp1251::HIGH, &super::cp1251::BEST_FIT, u),
            Sbcs::Cp437 => {
                if u < 0x80 {
                    return u as u8;
                }
                if let Some(i) = super::cp437::HIGH.iter().position(|&c| c == u) {
                    return 0x80u8.wrapping_add(i as u8);
                }
                super::cp437::BEST_FIT
                    .binary_search_by_key(&u, |&(c, _)| c)
                    .ok()
                    .and_then(|i| super::cp437::BEST_FIT.get(i))
                    .map_or(b'?', |&(_, b)| b)
            }
        }
    }
}

/// CP_SYMBOL's byte for `u`: itself below 0x20, the low byte of U+F020..U+F0FF.
// Wine: dlls/kernelbase/locale.c wcstombs_cpsymbol
fn symbol_byte(u: u16) -> Option<u8> {
    match u {
        0..0x20 => Some(u as u8),
        0xf020..=0xf0ff => Some((u & 0xff) as u8),
        _ => None,
    }
}

/// A single-byte WideCharTable from its high half and best-fit list: `u`'s own byte, else its
/// best fit, else '?'.
fn table_from(high: &[u16; 128], best_fit: &[(u16, u8)], u: u16) -> u8 {
    if u < 0x80 {
        return u as u8;
    }
    if let Some(i) = high.iter().position(|&c| c == u) {
        return 0x80u8.wrapping_add(i as u8);
    }
    best_fit
        .binary_search_by_key(&u, |&(c, _)| c)
        .ok()
        .and_then(|i| best_fit.get(i))
        .map_or(b'?', |&(_, b)| b)
}

#[win32_derive::dllexport]
pub fn GetOEMCP(_ctx: &mut Context) -> u32 {
    437 // the US OEM code page, alongside GetACP's 1252
}
