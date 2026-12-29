//! Wide-character (UTF-16) strings and character classes: the C locale's, as msvcrt has them
//! before a program calls setlocale (towlower maps A-Z only; classes below U+0100 come from
//! msvcrt's _pwctype table).

use runtime::Context;

use super::string::{NLSCMPERROR, at};
use super::{EINVAL, ERANGE, set_errno};

/// The wide character at index `i` of the string at `s`.
fn wc(ctx: &Context, s: u32, i: usize) -> u16 {
    ctx.memory.read::<u16>(at(s, i.wrapping_mul(2)))
}

fn set_wc(ctx: &mut Context, s: u32, i: usize, c: u16) {
    ctx.memory.write::<u16>(at(s, i.wrapping_mul(2)), c);
}

fn wlen(ctx: &Context, s: u32) -> usize {
    let mut n = 0usize;
    while wc(ctx, s, n) != 0 {
        n = n.wrapping_add(1);
    }
    n
}

/// Length of wide string `s`, checking at most `max` UTF-16 code units.
// C / MSDN: wcsnlen
// Wine: dlls/msvcrt/wcs.c wcsnlen
#[win32_derive::dllexport(cdecl)]
pub fn wcsnlen(ctx: &mut Context, s: u32, #[size_t] max: u32) -> u32 {
    let start = runtime::fold(s) as usize;
    let Some(rest) = ctx.memory.bytes.get(start..) else {
        return 0;
    };
    let max_units = (max as usize).min(rest.len() >> 1);
    for i in 0..max_units {
        let off = i.saturating_mul(2);
        if rest.get(off..off.saturating_add(2)) == Some(&[0, 0]) {
            return i as u32;
        }
    }
    max_units as u32
}

/// Copies at most n characters and pads with NULs to n; no terminator if src is that long.
// Wine: dlls/msvcrt/wcs.c wcsncpy.
#[win32_derive::dllexport(cdecl)]
pub fn wcsncpy(ctx: &mut Context, dst: u32, src: u32, #[size_t(nothing)] n: u32) -> u32 {
    let mut ended = false;
    for i in 0..n as usize {
        let c = if ended { 0 } else { wc(ctx, src, i) };
        ended |= c == 0;
        set_wc(ctx, dst, i, c);
    }
    dst
}

/// Appends at most n characters of src, and a NUL.
// Wine: dlls/msvcrt/wcs.c wcsncat.
#[win32_derive::dllexport(cdecl)]
pub fn wcsncat(ctx: &mut Context, dst: u32, src: u32, #[size_t] n: u32) -> u32 {
    let end = wlen(ctx, dst);
    let mut i = 0usize;
    while i < n as usize {
        let c = wc(ctx, src, i);
        if c == 0 {
            break;
        }
        set_wc(ctx, dst, end.wrapping_add(i), c);
        i = i.wrapping_add(1);
    }
    set_wc(ctx, dst, end.wrapping_add(i), 0);
    dst
}

/// The first `ch` in the string, the terminator included.
// Wine: dlls/msvcrt/wcs.c wcschr.
#[win32_derive::dllexport(cdecl)]
pub fn wcschr(ctx: &mut Context, s: u32, ch: u32) -> u32 {
    let ch = ch as u16;
    let mut i = 0usize;
    loop {
        let c = wc(ctx, s, i);
        if c == ch {
            return at(s, i.wrapping_mul(2));
        }
        if c == 0 {
            return 0;
        }
        i = i.wrapping_add(1);
    }
}

/// The last `ch` in the string, the terminator included.
// Wine: dlls/msvcrt/wcs.c wcsrchr.
#[win32_derive::dllexport(cdecl)]
pub fn wcsrchr(ctx: &mut Context, s: u32, ch: u32) -> u32 {
    let ch = ch as u16;
    let mut found = 0;
    let mut i = 0usize;
    loop {
        let c = wc(ctx, s, i);
        if c == ch {
            found = at(s, i.wrapping_mul(2));
        }
        if c == 0 {
            return found;
        }
        i = i.wrapping_add(1);
    }
}

/// The first occurrence of `sub` in `s`. An empty `sub` is found at `s`, unless `s` is empty
/// (Wine's loop never runs then: NULL).
// Wine: dlls/msvcrt/wcs.c wcsstr.
#[win32_derive::dllexport(cdecl)]
pub fn wcsstr(ctx: &mut Context, s: u32, sub: u32) -> u32 {
    let hay = ctx.memory.read_wstr(s).into_vec();
    let needle = ctx.memory.read_wstr(sub).into_vec();
    if hay.is_empty() {
        return 0;
    }
    if needle.is_empty() {
        return s;
    }
    (0..hay.len())
        .find(|&i| hay.get(i..).is_some_and(|t| t.starts_with(&needle)))
        .map_or(0, |i| at(s, i.wrapping_mul(2)))
}

/// The difference of the first differing characters within n (*a - *b), 0 if none.
// Wine: dlls/msvcrt/wcs.c wcsncmp: returns *str1 - *str2 (an earlier probe recorded -1/1: it ran
// the host Wine 9's msvcrt, issue 463).
#[win32_derive::dllexport(cdecl)]
pub fn wcsncmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    for i in 0..n as usize {
        let (c1, c2) = (wc(ctx, a, i), wc(ctx, b, i));
        if c1 != c2 || c1 == 0 {
            return i32::from(c1).wrapping_sub(i32::from(c2));
        }
    }
    0
}

/// The C locale's towlower: A-Z only.
// Wine: dlls/msvcrt/wcs.c _towlower_l: without an LC_CTYPE handle (the C locale), 'A'-'Z' only.
fn lower(c: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&c) {
        c.wrapping_add(32)
    } else {
        c
    }
}

/// The C locale's towupper: a-z only.
// Wine: dlls/msvcrt/wcs.c _towupper_l.
fn upper(c: u16) -> u16 {
    if (b'a' as u16..=b'z' as u16).contains(&c) {
        c.wrapping_sub(32)
    } else {
        c
    }
}

// Wine: dlls/msvcrt/wcs.c towlower
#[win32_derive::dllexport(cdecl)]
pub fn towlower(_ctx: &mut Context, c: u32) -> u32 {
    lower(c as u16) as u32
}

// Wine: dlls/msvcrt/wcs.c towupper
#[win32_derive::dllexport(cdecl)]
pub fn towupper(_ctx: &mut Context, c: u32) -> u32 {
    upper(c as u16) as u32
}

/// Case-insensitive comparison of at most `n` characters: the difference of the first
/// differing lowercased ones; NULL is _NLSCMPERROR (EINVAL).
// Wine: dlls/msvcrt/wcs.c _wcsicmp_l and _wcsnicmp_l (n 0 is 0 before the NULL check).
fn wicmp(ctx: &mut Context, a: u32, b: u32, n: usize) -> i32 {
    if n == 0 {
        return 0;
    }
    if a == 0 || b == 0 {
        set_errno(ctx, EINVAL);
        return NLSCMPERROR;
    }
    for i in 0..n {
        let (c1, c2) = (lower(wc(ctx, a, i)), lower(wc(ctx, b, i)));
        if c1 != c2 || c1 == 0 {
            return (c1 as i32).wrapping_sub(c2 as i32);
        }
    }
    0
}

// Wine: dlls/msvcrt/wcs.c _wcsicmp
#[win32_derive::dllexport(cdecl)]
pub fn _wcsicmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    wicmp(ctx, a, b, usize::MAX)
}

// Wine: dlls/msvcrt/wcs.c _wcsnicmp
#[win32_derive::dllexport(cdecl)]
pub fn _wcsnicmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    wicmp(ctx, a, b, n as usize)
}

/// A malloc'ed copy; NULL for NULL.
// Wine: dlls/msvcrt/wcs.c _wcsdup.
#[win32_derive::dllexport(cdecl)]
pub fn _wcsdup(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        return 0;
    }
    let n = wlen(ctx, s).wrapping_add(1);
    let p = super::heap::alloc(ctx, (n as u32).wrapping_mul(2));
    if p != 0 {
        for i in 0..n {
            let c = wc(ctx, s, i);
            set_wc(ctx, p, i, c);
        }
    }
    p
}

fn map_in_place(ctx: &mut Context, s: u32, f: fn(u16) -> u16) -> u32 {
    if s == 0 {
        set_errno(ctx, EINVAL);
        return 0;
    }
    let mut i = 0usize;
    loop {
        let c = wc(ctx, s, i);
        if c == 0 {
            return s;
        }
        set_wc(ctx, s, i, f(c));
        i = i.wrapping_add(1);
    }
}

/// Lower-cases in place (the C locale: A-Z).
// Wine: dlls/msvcrt/wcs.c _wcslwr (_wcslwr_s_l: NULL is EINVAL).
#[win32_derive::dllexport(cdecl)]
pub fn _wcslwr(ctx: &mut Context, s: u32) -> u32 {
    map_in_place(ctx, s, lower)
}

/// Upper-cases in place (the C locale: a-z).
// Wine: dlls/msvcrt/wcs.c _wcsupr (_wcsupr_s_l).
#[win32_derive::dllexport(cdecl)]
pub fn _wcsupr(ctx: &mut Context, s: u32) -> u32 {
    map_in_place(ctx, s, upper)
}

/// Character class bits (ctype.h): _UPPER 1, _LOWER 2, _DIGIT 4, _SPACE 8, _PUNCT 0x10,
/// _CONTROL 0x20, _BLANK 0x40, _HEX 0x80, _ALPHA 0x103 (0x100 and the case bits).
const UPPER: u16 = 0x1;
const LOWER: u16 = 0x2;
const DIGIT: u16 = 0x4;
const SPACE: u16 = 0x8;
const PUNCT: u16 = 0x10;
const CONTROL: u16 = 0x20;
const BLANK: u16 = 0x40;
const HEX: u16 = 0x80;
const ALPHA: u16 = 0x100;
/// ctype.h's _ALPHA mask: the alpha bit and both cases.
const C_ALPHA: u16 = ALPHA | UPPER | LOWER;

/// C1_DEFINED: GetStringTypeW's bit for an assigned character, which iswctype passes on above
/// U+00FF.
const DEFINED: u16 = 0x200;

/// msvcrt's _pwctype entry for U+0000..U+00FF (Latin-1), and GetStringTypeW(CT_CTYPE1)'s
/// classes above it.
// Wine: dlls/msvcrt/ctype.c MSVCRT__wctype as msvcrt.dll has it (_MSVCR_VER 0: tab and U+00A0
// are _BLANK; superscripts two, three and one are _DIGIT) and dlls/msvcrt/wcs.c _iswctype_l,
// which asks GetStringTypeW above U+00FF. Wine's CT_CTYPE1 table comes from the Unicode
// database's general categories (tools/make_unicode: L* alpha with Lu/Ll case, Nd digit,
// Z* space, Cc/Cf control, P* punct, symbols none of these; every assigned character
// C1_DEFINED) plus its special lists (blank: U+3000, U+FEFF; xdigit: the fullwidth hex
// digits; cntrl: the bidi and joiner formats). Rust has no general category: its Unicode
// properties stand in (alphabetic, case, white space, control, decimal digit; any other
// graphic character punct), the special lists are applied as Wine's, and every character but a
// noncharacter counts as defined. Characters where these disagree with Wine's table (symbols
// above U+00FF are punct here, unassigned ones defined) are registered as faked.
fn wctype(c: u16) -> u16 {
    if c < 0x100 {
        let b = c as u8;
        return match b {
            b'\t' => CONTROL | SPACE | BLANK,
            0x0a..=0x0d => CONTROL | SPACE,
            0x00..=0x1f | 0x7f..=0x9f => CONTROL,
            b' ' | 0xa0 => SPACE | BLANK,
            b'0'..=b'9' => DIGIT | HEX,
            b'A'..=b'F' => ALPHA | UPPER | HEX,
            b'a'..=b'f' => ALPHA | LOWER | HEX,
            b'G'..=b'Z' | 0xc0..=0xd6 | 0xd8..=0xde => ALPHA | UPPER,
            b'g'..=b'z' | 0xdf..=0xf6 | 0xf8..=0xff => ALPHA | LOWER,
            0xb2 | 0xb3 | 0xb9 => PUNCT | DIGIT,
            _ => PUNCT,
        };
    }
    let Some(ch) = char::from_u32(c as u32) else {
        return DEFINED; // a surrogate (Cs): defined, no class
    };
    let mut t = DEFINED;
    if ch.is_alphabetic() {
        t |= ALPHA;
    }
    if ch.is_uppercase() {
        t |= UPPER;
    }
    if ch.is_lowercase() {
        t |= LOWER;
    }
    if ch.is_whitespace() && c != 0x85 {
        t |= SPACE;
    }
    if ch.is_control() {
        t |= CONTROL;
    }
    if ch.is_numeric() && digit(c, 10).is_some() {
        t |= DIGIT;
    }
    if (0xff10..=0xff19).contains(&c)
        || (0xff21..=0xff26).contains(&c)
        || (0xff41..=0xff46).contains(&c)
    {
        t |= HEX;
    }
    if c == 0x3000 || c == 0xfeff {
        t |= BLANK;
    }
    if matches!(c, 0x070f | 0x200c..=0x200f | 0x202a..=0x202e | 0x206a..=0x206f | 0xfeff | 0xfff9..=0xfffb)
    {
        t |= CONTROL;
    }
    if (0xfdd0..=0xfdef).contains(&c) || c >= 0xfffe {
        t = 0; // noncharacters: unassigned
    }
    if t == DEFINED && !ch.is_alphanumeric() {
        crate::faked::faked!(
            "msvcrt",
            "iswctype above U+00FF: a symbol or unassigned character's class is guessed (Rust's Unicode properties, not Wine's CT_CTYPE1 table)"
        );
        t |= PUNCT;
    }
    t
}

/// iswctype: whether `c` has any class of `mask`; WEOF (0xffff) has none.
// Wine: dlls/msvcrt/wcs.c _iswctype_l.
#[win32_derive::dllexport(cdecl)]
pub fn iswctype(_ctx: &mut Context, c: u32, mask: u32) -> i32 {
    let c = c as u16;
    if c == 0xffff {
        return 0;
    }
    (wctype(c) & mask as u16) as i32
}

fn isw(c: u32, mask: u16) -> i32 {
    let c = c as u16;
    if c == 0xffff {
        0
    } else {
        (wctype(c) & mask) as i32
    }
}

// Wine: dlls/msvcrt/wcs.c iswalpha .. iswxdigit: _iswctype_l with these masks.
#[win32_derive::dllexport(cdecl)]
pub fn iswalpha(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, C_ALPHA)
}

// Wine: dlls/msvcrt/wcs.c iswalnum
#[win32_derive::dllexport(cdecl)]
pub fn iswalnum(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, C_ALPHA | DIGIT)
}

// Wine: dlls/msvcrt/wcs.c iswdigit
#[win32_derive::dllexport(cdecl)]
pub fn iswdigit(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, DIGIT)
}

// Wine: dlls/msvcrt/wcs.c iswupper
#[win32_derive::dllexport(cdecl)]
pub fn iswupper(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, UPPER)
}

// Wine: dlls/msvcrt/wcs.c iswlower
#[win32_derive::dllexport(cdecl)]
pub fn iswlower(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, LOWER)
}

// Wine: dlls/msvcrt/wcs.c iswspace
#[win32_derive::dllexport(cdecl)]
pub fn iswspace(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, SPACE)
}

// Wine: dlls/msvcrt/wcs.c iswpunct
#[win32_derive::dllexport(cdecl)]
pub fn iswpunct(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, PUNCT)
}

// Wine: dlls/msvcrt/wcs.c iswcntrl
#[win32_derive::dllexport(cdecl)]
pub fn iswcntrl(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, CONTROL)
}

// Wine: dlls/msvcrt/wcs.c iswxdigit
#[win32_derive::dllexport(cdecl)]
pub fn iswxdigit(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, HEX)
}

/// Printable: any class but control alone, as _BLANK|_PUNCT|_ALPHA|_DIGIT (space counts).
// Wine: dlls/msvcrt/wcs.c iswprint: _iswctype_l(wc, _BLANK | _PUNCT | _ALPHA | _DIGIT).
#[win32_derive::dllexport(cdecl)]
pub fn iswprint(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, BLANK | PUNCT | C_ALPHA | DIGIT)
}

// Wine: dlls/msvcrt/wcs.c iswgraph
#[win32_derive::dllexport(cdecl)]
pub fn iswgraph(_ctx: &mut Context, c: u32) -> i32 {
    isw(c, PUNCT | C_ALPHA | DIGIT)
}

/// The value of digit `c` below `base` (-1 if none): 0-9, a-z/A-Z, and the decimal digits of
/// the scripts listed (Arabic-Indic, Devanagari, ..., fullwidth).
// Wine: dlls/msvcrt/wcs.c wctoint: the same scripts' zeros.
fn digit(c: u16, base: u32) -> Option<u32> {
    const ZEROS: [u16; 17] = [
        0x660, 0x6f0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xc66, 0xce6, 0xd66, 0xe50, 0xed0, 0xf20,
        0x1040, 0x17e0, 0x1810, 0xff10,
    ];
    let v = match c {
        0x30..=0x39 => u32::from(c.wrapping_sub(0x30)),
        0x41..=0x5a => u32::from(c.wrapping_sub(0x41)).wrapping_add(10),
        0x61..=0x7a => u32::from(c.wrapping_sub(0x61)).wrapping_add(10),
        _ => {
            let z = ZEROS.iter().find(|&&z| c >= z && c <= z.wrapping_add(9))?;
            u32::from(c.wrapping_sub(*z))
        }
    };
    (v < base).then_some(v)
}

/// _wcstoi64: blanks (iswspace), a sign, "0x" for base 16 or 0 (taken even with no digit after
/// it), digits saturating at the 64-bit limits with ERANGE. *end is the string itself when no
/// digit was taken. Returns the value and the characters taken (None: an invalid parameter,
/// *end untouched).
// Wine: dlls/msvcrt/wcs.c _wcstoi64_l. A base of 1 or above 36 is an invalid parameter: 0, *end
// untouched, and (Wine 12's msvcrt.dll: tools/wineprobe/msvcrt_batch1) errno untouched too.
fn wcstoi64(ctx: &mut Context, s: u32, base: i32) -> (i64, Option<usize>) {
    if s == 0 || base == 1 || !(0..=36).contains(&base) {
        return (0, None);
    }
    let text = ctx.memory.read_wstr(s).into_vec();
    let at = |i: usize| text.get(i).copied().unwrap_or(0);
    let mut base = base as u32;
    let mut i = 0usize;
    while at(i) != 0 && wctype(at(i)) & SPACE != 0 {
        i = i.wrapping_add(1);
    }
    let negative = at(i) == b'-' as u16;
    if negative || at(i) == b'+' as u16 {
        i = i.wrapping_add(1);
    }
    let x = at(i.wrapping_add(1));
    if (base == 0 || base == 16)
        && digit(at(i), 1) == Some(0)
        && (x == b'x' as u16 || x == b'X' as u16)
    {
        base = 16;
        i = i.wrapping_add(2);
    }
    if base == 0 {
        base = if digit(at(i), 1) == Some(0) { 8 } else { 10 };
    }
    let (mut v, mut any) = (0i64, false);
    while let Some(d) = digit(at(i), base) {
        let d = i64::from(d);
        let next = v.checked_mul(i64::from(base)).and_then(|m| {
            if negative {
                m.checked_sub(d)
            } else {
                m.checked_add(d)
            }
        });
        v = match next {
            Some(n) => n,
            None => {
                set_errno(ctx, ERANGE);
                if negative { i64::MIN } else { i64::MAX }
            }
        };
        i = i.wrapping_add(1);
        any = true;
    }
    (v, Some(if any { i } else { 0 }))
}

fn store_end(ctx: &mut Context, end: u32, s: u32, used: Option<usize>) {
    if let (true, Some(used)) = (end != 0, used) {
        super::write_ptr(ctx, end, at(s, used.wrapping_mul(2)));
    }
}

/// strtol over a wide string (wctoint's digits).
// Wine: dlls/msvcrt/wcs.c wcstol (_wcstol_l: _wcstoi64_l clamped to long with ERANGE).
#[win32_derive::dllexport(cdecl)]
pub fn wcstol(ctx: &mut Context, s: u32, end: u32, base: i32) -> i32 {
    let (v, used) = wcstoi64(ctx, s, base);
    store_end(ctx, end, s, used);
    match i32::try_from(v) {
        Ok(v) => v,
        Err(_) => {
            set_errno(ctx, ERANGE);
            if v < 0 { i32::MIN } else { i32::MAX }
        }
    }
}

/// strtoul over a wide string.
// Wine: dlls/msvcrt/wcs.c wcstoul (_wcstoul_l): above ULONG_MAX is ULONG_MAX, below -ULONG_MAX is
// 1, both ERANGE; the rest is the 64-bit value truncated (negation wraps).
#[win32_derive::dllexport(cdecl)]
pub fn wcstoul(ctx: &mut Context, s: u32, end: u32, base: i32) -> u32 {
    let (v, used) = wcstoi64(ctx, s, base);
    store_end(ctx, end, s, used);
    if v > i64::from(u32::MAX) {
        set_errno(ctx, ERANGE);
        u32::MAX
    } else if v < -4_294_967_295 {
        set_errno(ctx, ERANGE);
        1
    } else {
        v as u32
    }
}

/// _wtoi: _wcstoi64 in base 10, clamped to int (ERANGE).
// Wine: dlls/msvcrt/wcs.c _wtoi (_wtoi_l).
#[win32_derive::dllexport(cdecl)]
pub fn _wtoi(ctx: &mut Context, s: u32) -> i32 {
    let (v, _) = wcstoi64(ctx, s, 10);
    match i32::try_from(v) {
        Ok(v) => v,
        Err(_) => {
            set_errno(ctx, ERANGE);
            if v < 0 { i32::MIN } else { i32::MAX }
        }
    }
}

// provenance: wine-informed dlls/msvcrt/wcs.c _wcstod_l _wtof (LGPL-2.1-or-later)
/// iswspace for scanning: U+3000 and the other Unicode blanks count.
pub(super) fn is_wspace(c: u16) -> bool {
    c != 0xffff && wctype(c) & SPACE != 0
}

/// wcstod: blanks (iswspace), then a decimal number as strtod reads it; `end` gets the string
/// itself when there is none. errno is ERANGE on overflow or underflow, left alone otherwise; a
/// NULL string is EINVAL (MSVCRT_CHECK_PMT).
// Wine: dlls/msvcrt/wcs.c _wcstod_l (fpnum_parse over the wide string: msvcrt reads no inf, nan
// or hexadecimal) (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn wcstod(ctx: &mut Context, s: u32, end: u32) -> f64 {
    if s == 0 {
        set_errno(ctx, EINVAL);
        if end != 0 {
            super::write_ptr(ctx, end, 0);
        }
        return 0.0;
    }
    let text = ctx.memory.read_wstr(s).into_vec();
    let blanks = text.iter().take_while(|&&c| is_wspace(c)).count();
    // The number's characters are ASCII: stop at the first that isn't.
    let ascii: Vec<u8> = text
        .get(blanks..)
        .unwrap_or(&[])
        .iter()
        .map_while(|&c| u8::try_from(c).ok().filter(u8::is_ascii))
        .collect();
    let (v, used, erange) = super::string::parse_float(&ascii);
    store_end(
        ctx,
        end,
        s,
        Some(if used == 0 {
            0
        } else {
            blanks.wrapping_add(used)
        }),
    );
    if erange {
        set_errno(ctx, ERANGE);
    }
    v
}

// Wine: dlls/msvcrt/wcs.c _wtof (_wcstod_l(str, NULL, NULL)).
#[win32_derive::dllexport(cdecl)]
pub fn _wtof(ctx: &mut Context, s: u32) -> f64 {
    wcstod(ctx, s, 0)
}
