//! Wine's kernel32 conformance checks (third_party/wine/wine-12.0-rc1/dlls/kernel32/tests),
//! ported to call winapi's exports directly. Each test names the Wine test function and lines
//! it ports. Expected values are Wine's (the `ok()` conditions, without the `broken()`
//! alternatives for old Windows versions), never what winapi happens to return.
//! Checks a test leaves out are listed with the reason, and what winapi does less than Wine
//! is in the faked registry (faked.rs).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_NOT_OWNER: u32 = 288;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_NO_MORE_FILES: u32 = 18;

const BUF: u32 = 0x3000;

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &[u16]) {
    for (i, &u) in s.iter().enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

fn get_w(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u16> {
    (0..n)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i as u32))
        .collect()
}

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn get_a(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ctx.memory.read::<u8>(addr + i as u32))
        .collect()
}

// ---- code pages: locale.c test_GetCPInfo (5029-5100)

/// locale.c:5035-5039 CP_SYMBOL fails with ERROR_INVALID_PARAMETER; 5041-5056 UTF-7: '?' and 0
/// default characters, no lead bytes, MaxCharSize 5; 5072-5087 UTF-8: the same with 4.
/// (GetCPInfoExW's checks are left out: winapi has no GetCPInfoExW.)
#[test]
fn get_cp_info() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert!(!GetCPInfo(&mut ctx, 42, Ptr::new(BUF)));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    for (cp, max) in [(65000u32, 5u32), (65001, 4)] {
        put_a(&mut ctx, BUF, &[b'-'; 20]);
        assert!(GetCPInfo(&mut ctx, cp, Ptr::new(BUF)), "cp {cp}");
        assert_eq!(ctx.memory.read::<u32>(BUF), max, "MaxCharSize of {cp}");
        assert_eq!(get_a(&ctx, BUF + 4, 2), [0x3f, 0], "DefaultChar of {cp}");
        assert_eq!(get_a(&ctx, BUF + 6, 12), [0; 12], "LeadByte of {cp}");
    }
}

/// GetCPInfo of the ANSI and OEM code pages the program is told about (GetACP, GetOEMCP) and
/// of CP_ACP succeeds: codepage.c:1157-1172 (GetCPInfo(CP_ACP), CP_THREAD_ACP) and
/// kernelbase/locale.c get_codepage_table; a NULL CPINFO is ERROR_INVALID_PARAMETER.
#[test]
fn get_cp_info_of_the_process_code_pages() {
    let mut ctx = context();
    for cp in [GetACP(&mut ctx), GetOEMCP(&mut ctx), 0, 1, 3] {
        assert!(GetCPInfo(&mut ctx, cp, Ptr::new(BUF)), "cp {cp}");
        assert_eq!(ctx.memory.read::<u32>(BUF), 1);
    }
    set_last_error(0xdeadbeef);
    assert!(!GetCPInfo(&mut ctx, 0, Ptr::new(0)));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

// ---- character types: locale.c test_GetStringTypeW (5282-5455)

const C1_UPPER: u16 = 0x1;
const C1_LOWER: u16 = 0x2;
const C1_DIGIT: u16 = 0x4;
const C1_SPACE: u16 = 0x8;
const C1_PUNCT: u16 = 0x10;
const C1_CNTRL: u16 = 0x20;
const C1_BLANK: u16 = 0x40;
const C1_ALPHA: u16 = 0x100;
const C1_DEFINED: u16 = 0x200;
const C3_HIGHSURROGATE: u16 = 0x800;
const C3_LOWSURROGATE: u16 = 0x1000;
const C3_KASHIDA: u16 = 0x200;

fn types_w(ctx: &mut runtime::Context, ty: u32, s: &[u16]) -> Vec<u16> {
    put_w(ctx, 0x2000, s);
    put_w(ctx, BUF, &[0; 32]);
    assert!(GetStringTypeW(
        ctx,
        ty,
        Ptr::new(0x2000),
        s.len() as i32,
        Ptr::new(BUF)
    ));
    get_w(ctx, BUF, s.len())
}

// provenance: wine-data dlls/kernel32/tests/locale.c test_GetStringTypeW (LGPL-2.1-or-later)
#[test]
fn get_string_type_w() {
    let mut ctx = context();
    // locale.c:5355-5368: a NULL source is ERROR_INVALID_PARAMETER whatever the count.
    for (count, out) in [(0, 0), (0, BUF), (5, BUF)] {
        set_last_error(0xdeadbeef);
        assert!(!GetStringTypeW(
            &mut ctx,
            1,
            Ptr::new(0),
            count,
            Ptr::new(out)
        ));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }
    // 5370-5373 blanks
    let blanks = [0x9, 0x20, 0xa0, 0x3000, 0xfeff];
    let blanks_new = [
        C1_SPACE | C1_CNTRL | C1_BLANK | C1_DEFINED,
        C1_SPACE | C1_BLANK | C1_DEFINED,
        C1_SPACE | C1_BLANK | C1_DEFINED,
        C1_SPACE | C1_BLANK | C1_DEFINED,
        C1_CNTRL | C1_BLANK | C1_DEFINED,
    ];
    assert_eq!(types_w(&mut ctx, 1, &blanks), blanks_new);
    // 5375-5378 alpha (Lu, Ll, Lt)
    let alpha_old = [
        C1_UPPER | C1_ALPHA,
        C1_LOWER | C1_ALPHA,
        C1_UPPER | C1_LOWER | C1_ALPHA,
    ];
    let got = types_w(&mut ctx, 1, &[0x47, 0x67, 0x1c5]);
    for i in 0..3 {
        assert_eq!(got[i], C1_DEFINED | alpha_old[i]);
    }
    // 5379-5382 undefined
    assert_eq!(
        types_w(&mut ctx, 1, &[0x378, 0x379, 0x5ff, 0xfff8, 0xfffe]),
        [0; 5]
    );
    // 5384-5387 oldpunc
    let oldpunc = [0x2c2, 0x2e5, 0x322, 0x482, 0x6de, 0xffe0, 0xffe9, 0x2153];
    assert_eq!(types_w(&mut ctx, 1, &oldpunc), [C1_DEFINED; 8]);
    // 5389-5392 changed
    let changed = [0x2b0, 0x2160, 0x600, 0xad, 0x1f88, 0x294, 0x903];
    let changed_new = [
        C1_ALPHA | C1_DEFINED,
        C1_ALPHA | C1_DEFINED,
        C1_CNTRL | C1_DEFINED,
        C1_PUNCT | C1_CNTRL | C1_DEFINED,
        C1_UPPER | C1_LOWER | C1_ALPHA | C1_DEFINED,
        C1_ALPHA | C1_DEFINED,
        C1_DEFINED,
    ];
    assert_eq!(types_w(&mut ctx, 1, &changed), changed_new);
    // 5394-5397 punct
    let punct = [0x5f, 0x2d, 0x28, 0x29, 0xab, 0xbb, 0x21];
    assert_eq!(types_w(&mut ctx, 1, &punct), [C1_PUNCT | C1_DEFINED; 7]);
    // 5400-5418: the special cases have the bit.
    let punct_special = [
        0x24, 0x2b, 0x3c, 0x3e, 0x5e, 0x60, 0x7c, 0x7e, 0xa2, 0xbe, 0xd7, 0xf7,
    ];
    for (c, t) in punct_special
        .iter()
        .zip(types_w(&mut ctx, 1, &punct_special))
    {
        assert!(t & C1_PUNCT != 0, "{c:#x}: {t:#x}");
    }
    for (c, t) in [0xb2, 0xb3, 0xb9]
        .iter()
        .zip(types_w(&mut ctx, 1, &[0xb2, 0xb3, 0xb9]))
    {
        assert!(t & C1_DIGIT != 0, "{c:#x}: {t:#x}");
    }
    for t in types_w(&mut ctx, 1, &[0x2071, 0x207f]) {
        assert!(t & C1_LOWER != 0);
    }
    let cntrl_special = [
        0x070f, 0x200c, 0x200d, 0x200e, 0x200f, 0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x206a,
        0x206b, 0x206c, 0x206d, 0x206e, 0x206f, 0xfeff, 0xfff9, 0xfffa, 0xfffb,
    ];
    for (c, t) in cntrl_special
        .iter()
        .zip(types_w(&mut ctx, 1, &cntrl_special))
    {
        assert!(t & C1_CNTRL != 0, "{c:#x}: {t:#x}");
    }
    for t in types_w(&mut ctx, 1, &[0x09, 0x0d, 0x85]) {
        assert!(t & C1_SPACE != 0);
    }
    // 5420-5424 alpha_thai
    let alpha_thai = [
        0xe31, 0xe34, 0xe35, 0xe36, 0xe37, 0xe38, 0xe39, 0xe3a, 0xe47, 0xe48, 0xe49, 0xe4a, 0xe4b,
        0xe4c, 0xe4d, 0xe4e, 0x1885, 0x1886,
    ];
    assert_eq!(
        types_w(&mut ctx, 1, &alpha_thai),
        [C1_ALPHA | C1_DEFINED; 18]
    );
    // 5426-5438 surrogates
    assert_eq!(types_w(&mut ctx, 4, &[0xd800]), [C3_HIGHSURROGATE]);
    assert_eq!(types_w(&mut ctx, 4, &[0xdc00]), [C3_LOWSURROGATE]);
    // 5440-5446 Zl, Zp
    assert_eq!(
        types_w(&mut ctx, 1, &[0x2028, 0x2029]),
        [C1_DEFINED | C1_SPACE; 2]
    );
    // 5448-5457 kashida
    for c in 0x600..=0x6ffu16 {
        let t = types_w(&mut ctx, 4, &[c])[0];
        assert_eq!(t & C3_KASHIDA != 0, c == 0x640, "{c:#x}: {t:#x}");
    }
}

/// GetStringTypeW with a count of -1 classifies the terminator too (Wine: lstrlenW(src) + 1),
/// and a type other than CT_CTYPE1/2/3 is ERROR_INVALID_PARAMETER (kernelbase/locale.c
/// GetStringTypeW). GetStringTypeA classifies the Windows-1252 characters as GetStringTypeW
/// classifies their Unicode equivalents (kernelbase/locale.c GetStringTypeA).
#[test]
fn get_string_type_lengths_and_ansi() {
    let mut ctx = context();
    let counted = types_w(&mut ctx, 1, &[0x41, 0x20, 0]);
    put_w(&mut ctx, 0x2000, &[0x41, 0x20, 0]);
    put_w(&mut ctx, BUF, &[0xffff; 4]);
    assert!(GetStringTypeW(
        &mut ctx,
        1,
        Ptr::new(0x2000),
        -1,
        Ptr::new(BUF)
    ));
    assert_eq!(get_w(&ctx, BUF, 4), [counted, vec![0xffff]].concat());
    set_last_error(0xdeadbeef);
    assert!(!GetStringTypeW(
        &mut ctx,
        3,
        Ptr::new(0x2000),
        1,
        Ptr::new(BUF)
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

    // 0x80 is the euro sign (U+20AC) in 1252, 0xe9 e-acute (U+00E9).
    put_a(&mut ctx, 0x2100, &[b'g', b'7', 0x80, 0xe9, 0]);
    assert!(GetStringTypeA(
        &mut ctx,
        0x409,
        1,
        Ptr::new(0x2100),
        -1,
        Ptr::new(BUF)
    ));
    let a = get_w(&ctx, BUF, 5);
    let w = types_w(&mut ctx, 1, &[0x67, 0x37, 0x20ac, 0xe9, 0]);
    assert_eq!(a, w);
    set_last_error(0xdeadbeef);
    assert!(!GetStringTypeA(
        &mut ctx,
        0x409,
        8,
        Ptr::new(0x2100),
        1,
        Ptr::new(BUF)
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

// ---- LCMapString: locale.c test_LCMapStringA (2332-2496), test_lcmapstring_unicode

const LOCALE_USER_DEFAULT: u32 = 0x400;
const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;

fn lcmap_a(ctx: &mut runtime::Context, flags: u32, src: &[u8], dst: u32, dstlen: i32) -> i32 {
    put_a(ctx, 0x2000, src);
    put_a(ctx, 0x2000 + src.len() as u32, &[0]);
    LCMapStringA(
        ctx,
        LOCALE_USER_DEFAULT,
        flags,
        Ptr::new(0x2000),
        -1,
        Ptr::new(dst),
        dstlen,
    )
}

#[test]
fn lcmap_string_a() {
    let mut ctx = context();
    let upper: &[u8] = b"\tJUST! A, TEST; STRING 1/*+-.\r\n";
    let lower: &[u8] = b"\tjust! a, test; string 1/*+-.\r\n";
    let stripped: &[u8] = b"justateststring1";
    // 2340-2346 LOCALE_USE_CP_ACP | LCMAP_LOWERCASE
    let n = lcmap_a(
        &mut ctx,
        LOCALE_USE_CP_ACP | LCMAP_LOWERCASE,
        lower,
        BUF,
        256,
    );
    assert_eq!(n, lower.len() as i32 + 1);
    assert_eq!(get_a(&ctx, BUF, lower.len()), lower);
    // 2348-2352 lower and upper together: ERROR_INVALID_FLAGS
    set_last_error(0xdeadbeef);
    assert_eq!(
        lcmap_a(&mut ctx, LCMAP_LOWERCASE | LCMAP_UPPERCASE, upper, BUF, 256),
        0
    );
    assert_eq!(last_error(), ERROR_INVALID_FLAGS);
    // 2354-2365 lcmap_invalid_flags (2304-2330)
    const HIRA: u32 = 0x10_0000;
    const KATA: u32 = 0x20_0000;
    const HALF: u32 = 0x40_0000;
    const FULL: u32 = 0x80_0000;
    const SIMP: u32 = 0x200_0000;
    const TRAD: u32 = 0x400_0000;
    let invalid = [
        0,
        HIRA | KATA,
        HALF | FULL,
        TRAD | SIMP,
        LCMAP_LOWERCASE | SORT_STRINGSORT,
        LCMAP_UPPERCASE | NORM_IGNORESYMBOLS,
        LCMAP_LOWERCASE | NORM_IGNORESYMBOLS,
        LCMAP_UPPERCASE | NORM_IGNORENONSPACE,
        LCMAP_LOWERCASE | NORM_IGNORENONSPACE,
        HIRA | NORM_IGNORENONSPACE,
        HIRA | NORM_IGNORESYMBOLS,
        HIRA | SIMP,
        HIRA | TRAD,
        KATA | NORM_IGNORENONSPACE,
        KATA | NORM_IGNORESYMBOLS,
        KATA | SIMP,
        KATA | TRAD,
        FULL | NORM_IGNORENONSPACE,
        FULL | NORM_IGNORESYMBOLS,
        FULL | SIMP,
        FULL | TRAD,
        HALF | NORM_IGNORENONSPACE,
        HALF | NORM_IGNORESYMBOLS,
        HALF | SIMP,
        HALF | TRAD,
    ];
    for f in invalid {
        put_a(&mut ctx, BUF, b"foo\0");
        set_last_error(0xdeadbeef);
        assert_eq!(lcmap_a(&mut ctx, f, lower, BUF, 256), 0, "flags {f:#x}");
        assert_eq!(last_error(), ERROR_INVALID_FLAGS, "flags {f:#x}");
    }
    // 2367-2381 LCMAP_LOWERCASE, LCMAP_UPPERCASE
    assert_eq!(
        lcmap_a(&mut ctx, LCMAP_LOWERCASE, upper, BUF, 256),
        upper.len() as i32 + 1
    );
    assert_eq!(get_a(&ctx, BUF, lower.len() + 1), [lower, b"\0"].concat());
    assert_eq!(
        lcmap_a(&mut ctx, LCMAP_UPPERCASE, lower, BUF, 256),
        lower.len() as i32 + 1
    );
    assert_eq!(get_a(&ctx, BUF, upper.len() + 1), [upper, b"\0"].concat());
    // 2383-2388 overflow
    set_last_error(0xdeadbeef);
    assert_eq!(lcmap_a(&mut ctx, LCMAP_UPPERCASE, lower, BUF, 4), 0);
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
    // 2390-2413 in place
    for (flags, from, to) in [
        (LCMAP_UPPERCASE, lower, upper),
        (LCMAP_LOWERCASE, upper, lower),
    ] {
        put_a(&mut ctx, 0x2000, from);
        put_a(&mut ctx, 0x2000 + from.len() as u32, &[0]);
        let n = LCMapStringA(
            &mut ctx,
            LOCALE_USER_DEFAULT,
            flags,
            Ptr::new(0x2000),
            -1,
            Ptr::new(0x2000),
            256,
        );
        assert_eq!(n, from.len() as i32 + 1);
        assert_eq!(get_a(&ctx, 0x2000, to.len()), to);
    }
    // 2415-2422 otherwise src == dst fails
    set_last_error(0xdeadbeef);
    let n = LCMapStringA(
        &mut ctx,
        LOCALE_USER_DEFAULT,
        LCMAP_SORTKEY | LCMAP_UPPERCASE,
        Ptr::new(0x2000),
        10,
        Ptr::new(0x2000),
        256,
    );
    assert_eq!(n, 0);
    assert_eq!(last_error(), ERROR_INVALID_FLAGS);
    // (2424-2464, LCMAP_SORTKEY: winapi doesn't build sort keys; unimplemented_call.)
    // 2466-2472 NORM_IGNORENONSPACE leaves an ASCII string as it is
    put_a(&mut ctx, BUF, b"foo\0");
    assert_eq!(
        lcmap_a(&mut ctx, NORM_IGNORENONSPACE, lower, BUF, 256),
        lower.len() as i32 + 1
    );
    assert_eq!(get_a(&ctx, BUF, lower.len()), lower);
    // 2474-2488 NORM_IGNORESYMBOLS (with or without NORM_IGNORENONSPACE)
    for f in [NORM_IGNORESYMBOLS, NORM_IGNORESYMBOLS | NORM_IGNORENONSPACE] {
        put_a(&mut ctx, BUF, b"foo\0");
        assert_eq!(
            lcmap_a(&mut ctx, f, lower, BUF, 256),
            stripped.len() as i32 + 1
        );
        assert_eq!(
            get_a(&ctx, BUF, stripped.len() + 1),
            [stripped, b"\0"].concat()
        );
    }
    // 2490-2495 srclen 0
    set_last_error(0xdeadbeef);
    let n = LCMapStringA(
        &mut ctx,
        LOCALE_USER_DEFAULT,
        0,
        Ptr::new(0x2000),
        0,
        Ptr::new(BUF),
        256,
    );
    assert_eq!(n, 0);
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

fn lcmap_w(
    ctx: &mut runtime::Context,
    flags: u32,
    src: &[u16],
    srclen: i32,
    dst: u32,
    dstlen: i32,
) -> i32 {
    put_w(ctx, 0x2000, src);
    LCMapStringW(
        ctx,
        LOCALE_USER_DEFAULT,
        flags,
        Ptr::new(0x2000),
        srclen,
        Ptr::new(dst),
        dstlen,
    )
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// locale.c test_lcmapstring_unicode (2512-2856), the checks of what winapi implements: case
/// mapping, in-place mapping, overflow, size queries, the source length and symbols. (Kana, width, Chinese and sort-key checks are left out: winapi doesn't carry
/// Wine's charmaps or sort keys, an unimplemented_call.)
#[test]
fn lcmap_string_w() {
    let mut ctx = context();
    let upper = w("\tJUST! A, TEST; STRING 1/*+-.\r\n");
    let lower = w("\tjust! a, test; string 1/*+-.\r\n");
    let stripped = w("justateststring1");
    let n = upper.len() as i32;
    // lowercase, uppercase
    assert_eq!(lcmap_w(&mut ctx, LCMAP_LOWERCASE, &upper, -1, BUF, 256), n);
    assert_eq!(get_w(&ctx, BUF, lower.len()), lower);
    assert_eq!(lcmap_w(&mut ctx, LCMAP_UPPERCASE, &lower, -1, BUF, 256), n);
    assert_eq!(get_w(&ctx, BUF, upper.len()), upper);
    // lower and upper: ERROR_INVALID_FLAGS
    set_last_error(0xdeadbeef);
    assert_eq!(
        lcmap_w(
            &mut ctx,
            LCMAP_LOWERCASE | LCMAP_UPPERCASE,
            &upper,
            -1,
            BUF,
            256
        ),
        0
    );
    assert_eq!(last_error(), ERROR_INVALID_FLAGS);
    // a size query
    assert_eq!(lcmap_w(&mut ctx, LCMAP_UPPERCASE, &lower, -1, 0, 0), n);
    // overflow
    set_last_error(0xdeadbeef);
    assert_eq!(lcmap_w(&mut ctx, LCMAP_UPPERCASE, &lower, -1, BUF, 4), 0);
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
    // in place
    put_w(&mut ctx, 0x2000, &lower);
    let r = LCMapStringW(
        &mut ctx,
        LOCALE_USER_DEFAULT,
        LCMAP_UPPERCASE,
        Ptr::new(0x2000),
        -1,
        Ptr::new(0x2000),
        256,
    );
    assert_eq!(r, n);
    assert_eq!(get_w(&ctx, 0x2000, upper.len()), upper);
    // otherwise src == dst is ERROR_INVALID_FLAGS
    set_last_error(0xdeadbeef);
    let r = LCMapStringW(
        &mut ctx,
        LOCALE_USER_DEFAULT,
        LCMAP_SORTKEY | LCMAP_UPPERCASE,
        Ptr::new(0x2000),
        10,
        Ptr::new(0x2000),
        256,
    );
    assert_eq!(r, 0);
    assert_eq!(last_error(), ERROR_INVALID_FLAGS);
    // NORM_IGNORESYMBOLS
    assert_eq!(
        lcmap_w(&mut ctx, NORM_IGNORESYMBOLS, &lower, -1, BUF, 256),
        stripped.len() as i32
    );
    assert_eq!(get_w(&ctx, BUF, stripped.len()), stripped);
    // srclen 0, a negative dstlen
    for (srclen, dstlen) in [(0, 256), (-1, -1)] {
        set_last_error(0xdeadbeef);
        assert_eq!(
            lcmap_w(&mut ctx, LCMAP_UPPERCASE, &upper, srclen, BUF, dstlen),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }
    // a NULL source
    set_last_error(0xdeadbeef);
    let r = LCMapStringW(
        &mut ctx,
        LOCALE_USER_DEFAULT,
        LCMAP_UPPERCASE,
        Ptr::new(0),
        -1,
        Ptr::new(BUF),
        256,
    );
    assert_eq!(r, 0);
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

/// locale.c test_SpecialCasing (7810-7930): characters whose full case mapping is several
/// characters map to themselves (one unit), and Greek with YPOGEGRAMMENI/PROSGEGRAMMENI to its
/// titlecase pair, with and without LCMAP_LINGUISTIC_CASING (no row has a linguistic value
/// of its own). LCMapStringEx's locale is the table's; LCMapStringW of the default locale
/// is the same function here (kernelbase/locale.c LCMapStringW).
#[test]
fn lcmap_string_special_casing() {
    let mut ctx = context();
    // (upper?, ch, exp: 0 if itself)
    let rows: [(bool, u16, u16); 71] = [
        (true, 0x00DF, 0),
        (true, 0xFB00, 0),
        (true, 0xFB01, 0),
        (true, 0xFB02, 0),
        (true, 0xFB03, 0),
        (true, 0xFB04, 0),
        (true, 0xFB05, 0),
        (true, 0xFB06, 0),
        (true, 0x0587, 0),
        (true, 0xFB13, 0),
        (true, 0xFB14, 0),
        (true, 0xFB15, 0),
        (true, 0xFB16, 0),
        (true, 0xFB17, 0),
        (true, 0x0149, 0),
        (true, 0x0390, 0),
        (true, 0x03B0, 0),
        (true, 0x01F0, 0),
        (true, 0x1E96, 0),
        (true, 0x1E97, 0),
        (true, 0x1E98, 0),
        (true, 0x1E99, 0),
        (true, 0x1E9A, 0),
        (true, 0x1F50, 0),
        (true, 0x1F52, 0),
        (true, 0x1F54, 0),
        (true, 0x1F56, 0),
        (true, 0x1FB6, 0),
        (true, 0x1FC6, 0),
        (true, 0x1FD2, 0),
        (true, 0x1FD3, 0),
        (true, 0x1FD6, 0),
        (true, 0x1FD7, 0),
        (true, 0x1FE2, 0),
        (true, 0x1FE3, 0),
        (true, 0x1FE4, 0),
        (true, 0x1FE6, 0),
        (true, 0x1FE7, 0),
        (true, 0x1FF6, 0),
        (true, 0x1F80, 0x1F88),
        (true, 0x1F81, 0x1F89),
        (true, 0x1F82, 0x1F8A),
        (true, 0x1F83, 0x1F8B),
        (true, 0x1F84, 0x1F8C),
        (true, 0x1F85, 0x1F8D),
        (true, 0x1F86, 0x1F8E),
        (true, 0x1F87, 0x1F8F),
        (false, 0x1F88, 0x1F80),
        (false, 0x1F89, 0x1F81),
        (false, 0x1F8A, 0x1F82),
        (false, 0x1F8B, 0x1F83),
        (false, 0x1F8C, 0x1F84),
        (false, 0x1F8D, 0x1F85),
        (false, 0x1F8E, 0x1F86),
        (false, 0x1F8F, 0x1F87),
        (true, 0x1F90, 0x1F98),
        (true, 0x1F91, 0x1F99),
        (true, 0x1F92, 0x1F9A),
        (true, 0x1F93, 0x1F9B),
        (true, 0x1F94, 0x1F9C),
        (true, 0x1F95, 0x1F9D),
        (true, 0x1F96, 0x1F9E),
        (true, 0x1F97, 0x1F9F),
        (false, 0x1FA8, 0x1FA0),
        (false, 0x1FA9, 0x1FA1),
        (false, 0x1FAA, 0x1FA2),
        (false, 0x1FAB, 0x1FA3),
        (false, 0x1FAC, 0x1FA4),
        (false, 0x1FAD, 0x1FA5),
        (false, 0x1FAE, 0x1FA6),
        (false, 0x1FAF, 0x1FA7),
    ];
    for (upper, ch, exp) in rows {
        let exp = if exp == 0 { ch } else { exp };
        let flags = if upper {
            LCMAP_UPPERCASE
        } else {
            LCMAP_LOWERCASE
        };
        for f in [flags, flags | LCMAP_LINGUISTIC_CASING] {
            put_w(&mut ctx, BUF, &[0; 8]);
            assert_eq!(lcmap_w(&mut ctx, f, &[ch], 1, BUF, 8), 1, "{ch:#x}");
            assert_eq!(get_w(&ctx, BUF, 1), [exp], "{ch:#x} flags {f:#x}");
        }
    }
}

// ---- standard handles: console.c test_GetSetStdHandle (1742-1776)

#[test]
fn get_set_std_handle() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert_eq!(GetStdHandle(&mut ctx, 42), u32::MAX);
    assert_eq!(last_error(), ERROR_INVALID_HANDLE);
    set_last_error(0xdeadbeef);
    let h = GetStdHandle(&mut ctx, -10i32 as u32);
    assert_eq!(last_error(), 0xdeadbeef);
    set_last_error(0xdeadbeef);
    assert!(!SetStdHandle(&mut ctx, 42, h));
    assert_eq!(last_error(), ERROR_INVALID_HANDLE);
    set_last_error(0xdeadbeef);
    assert!(SetStdHandle(&mut ctx, -10i32 as u32, h));
    assert_eq!(last_error(), 0xdeadbeef);
    // console.c:4777-4780 SetStdHandle stores any value; GetStdHandle gives it back.
    assert!(SetStdHandle(&mut ctx, -10i32 as u32, 0xdeadbeef));
    assert_eq!(GetStdHandle(&mut ctx, -10i32 as u32), 0xdeadbeef);
    assert!(SetStdHandle(&mut ctx, -10i32 as u32, h));
    assert_eq!(GetStdHandle(&mut ctx, -10i32 as u32), h);
}

// ---- environment: environ.c test_GetEnvironmentStringsW (877-889), test_SetEnvironmentStrings

/// Each GetEnvironmentStrings(W) is a new copy (environ.c:882-886), freed with
/// FreeEnvironmentStrings (970-971: TRUE); the block lists `name=value` strings, each
/// terminated, then a nul (kernelbase/process.c GetEnvironmentStringsA/W).
#[test]
fn environment_strings() {
    in_own_process(concat!(module_path!(), "::environment_strings"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        env_set("testenv1", Some("heis".into()));
        env_set("Testenv2", Some("dyo".into()));
        let e1 = GetEnvironmentStringsW(&mut ctx);
        let e2 = GetEnvironmentStringsW(&mut ctx);
        assert!(e1 != 0 && e2 != 0 && e1 != e2);
        let want = w("testenv1=heis\0Testenv2=dyo\0");
        assert_eq!(get_w(&ctx, e1, want.len()), want);
        assert!(FreeEnvironmentStringsW(&mut ctx, Ptr::new(e1)));
        assert!(FreeEnvironmentStringsW(&mut ctx, Ptr::new(e2)));

        let a1 = GetEnvironmentStrings(&mut ctx);
        let a2 = GetEnvironmentStrings(&mut ctx);
        assert!(a1 != 0 && a1 != a2);
        let want = b"testenv1=heis\0Testenv2=dyo\0\0";
        assert_eq!(get_a(&ctx, a1, want.len()), want);
        assert!(FreeEnvironmentStringsA(&mut ctx, Ptr::new(a1)));
        assert!(FreeEnvironmentStringsA(&mut ctx, Ptr::new(a2)));
        // A deleted variable leaves the block.
        env_set("testenv1", None);
        env_set("testenv2", None);
        let e = GetEnvironmentStringsW(&mut ctx);
        assert_eq!(get_w(&ctx, e, 2), [0, 0]);
        assert!(FreeEnvironmentStringsW(&mut ctx, Ptr::new(e)));
    });
}

// ---- file searches: file.c test_FindNextFileA (2952-2967), test_FindFirstFileExA

/// FindFirstFile on a directory gives ".", then "..", then its entries (file.c:2996-3021), and
/// FindNextFile at the end fails with ERROR_NO_MORE_FILES (2961-2966); FindClose closes it
/// (TRUE). A handle that isn't a search is ERROR_INVALID_HANDLE for both (kernelbase/file.c
/// FindNextFileW, FindClose).
#[test]
fn find_next_file() {
    in_own_process(concat!(module_path!(), "::find_next_file"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        // A directory of the current one (an absolute path is under C:'s root, the initial
        // current directory).
        let base = std::env::temp_dir();
        std::env::set_current_dir(&base).unwrap();
        let rel = format!("winapi-k32cov-find-{}", std::process::id());
        let dir = base.join(&rel);
        std::fs::create_dir_all(dir.join("dir1")).unwrap();
        std::fs::write(dir.join("file1"), b"").unwrap();
        std::fs::write(dir.join("file2"), b"").unwrap();
        let pattern = format!("{rel}\\*\0");
        put_a(&mut ctx, 0x2000, pattern.as_bytes());
        let h = FindFirstFileA(&mut ctx, Ptr::new(0x2000), Ptr::new(BUF));
        assert!(!h.is_invalid());
        let name = |ctx: &runtime::Context| ctx.memory.read_str(BUF + 44);
        assert_eq!(name(&ctx), ".");
        assert!(FindNextFileA(&mut ctx, h, Ptr::new(BUF)));
        assert_eq!(name(&ctx), "..");
        let mut rest = Vec::new();
        while FindNextFileA(&mut ctx, h, Ptr::new(BUF)) {
            rest.push(name(&ctx));
        }
        assert_eq!(last_error(), ERROR_NO_MORE_FILES);
        rest.sort();
        assert_eq!(rest, ["dir1", "file1", "file2"]);
        assert!(FindClose(&mut ctx, h));

        set_last_error(0xdeadbeef);
        assert!(!FindNextFileA(&mut ctx, h, Ptr::new(BUF)));
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        set_last_error(0xdeadbeef);
        assert!(!FindClose(&mut ctx, crate::HANDLE::invalid()));
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);

        // The W functions, the same way.
        let pw: Vec<u16> = pattern.encode_utf16().collect();
        put_w(&mut ctx, 0x2000, &pw);
        let h = FindFirstFileW(&mut ctx, Ptr::new(0x2000), Ptr::new(BUF));
        assert!(!h.is_invalid());
        let mut n = 1;
        while FindNextFileW(&mut ctx, h, Ptr::new(BUF)) {
            n += 1;
        }
        assert_eq!((n, last_error()), (5, ERROR_NO_MORE_FILES));
        assert!(FindClose(&mut ctx, h));
        set_last_error(0xdeadbeef);
        assert!(!FindNextFileW(&mut ctx, h, Ptr::new(BUF)));
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

// ---- synchronization: sync.c test_mutex (283-390), test_semaphore (713-757)

#[test]
fn mutexes() {
    in_own_process(concat!(module_path!(), "::mutexes"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        put_a(&mut ctx, 0x2000, b"WineTestMutex\0");
        put_a(&mut ctx, 0x2100, b"WINETESTMUTEX\0");
        // sync.c:297-299 created: last error 0 (kernelbase CreateMutexExW: NtCreateMutant)
        set_last_error(0xdeadbeef);
        let h = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(0x2000));
        assert!(!h.is_null());
        assert_eq!(last_error(), 0);
        // 313-317 it can be waited for repeatedly by its owner
        for _ in 0..31 {
            assert_eq!(WaitForSingleObject(&mut ctx, h, u32::MAX), 0);
        }
        for _ in 0..31 {
            assert!(ReleaseMutex(&mut ctx, h));
        }
        // 351-354 releasing it once more: ERROR_NOT_OWNER
        set_last_error(0xdeadbeef);
        assert!(!ReleaseMutex(&mut ctx, h));
        assert_eq!(last_error(), ERROR_NOT_OWNER);
        // 378-388 the same name again: ERROR_ALREADY_EXISTS; another case: a new one, 0
        set_last_error(0xdeadbeef);
        let h2 = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(0x2000));
        assert!(!h2.is_null());
        assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
        assert!(CloseHandle(&mut ctx, h2));
        set_last_error(0xdeadbeef);
        let h3 = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(0x2100));
        assert!(!h3.is_null() && h3 != h);
        assert_eq!(last_error(), 0);
        assert!(CloseHandle(&mut ctx, h3));
        // An initially owned mutex is released once (kernelbase ReleaseMutex), not twice.
        let h4 = CreateMutexA(&mut ctx, Ptr::new(0), true, Ptr::new(0));
        assert!(ReleaseMutex(&mut ctx, h4));
        set_last_error(0xdeadbeef);
        assert!(!ReleaseMutex(&mut ctx, h4));
        assert_eq!(last_error(), ERROR_NOT_OWNER);
        // A name of another type: ERROR_INVALID_HANDLE (NtCreateSemaphore's
        // STATUS_OBJECT_TYPE_MISMATCH).
        set_last_error(0xdeadbeef);
        let s = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(0x2000));
        assert!(s.is_null());
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        // ReleaseMutex of something else: ERROR_INVALID_HANDLE (NtReleaseMutant).
        let e = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0));
        set_last_error(0xdeadbeef);
        assert!(!ReleaseMutex(&mut ctx, e));
        assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        assert!(CloseHandle(&mut ctx, h));
    });
}

#[test]
fn semaphores() {
    in_own_process(concat!(module_path!(), "::semaphores"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        put_a(&mut ctx, 0x2000, b"sync.c: Test Semaphore\0");
        put_a(&mut ctx, 0x2100, b"sync.c: TEST SEMAPHORE\0");
        // sync.c:719-722
        set_last_error(0xdeadbeef);
        let h = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(0x2000));
        assert!(!h.is_null());
        assert_eq!(last_error(), 0);
        // 724-728
        set_last_error(0xdeadbeef);
        let h2 = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(0x2000));
        assert!(!h2.is_null());
        assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
        assert!(CloseHandle(&mut ctx, h2));
        // 730-734
        set_last_error(0xdeadbeef);
        let h3 = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(0x2100));
        assert!(!h3.is_null());
        assert_eq!(last_error(), 0);
        assert!(CloseHandle(&mut ctx, h3));
        // Releasing: the previous count; past the maximum, ERROR_TOO_MANY_POSTS
        // (NtReleaseSemaphore's STATUS_SEMAPHORE_LIMIT_EXCEEDED).
        ctx.memory.write::<u32>(BUF, 0xdead);
        assert!(ReleaseSemaphore(&mut ctx, h, 1, Ptr::new(BUF)));
        assert_eq!(ctx.memory.read::<u32>(BUF), 0);
        set_last_error(0xdeadbeef);
        assert!(!ReleaseSemaphore(&mut ctx, h, 1, Ptr::new(BUF)));
        assert_eq!(last_error(), 298);
        assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
        assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102); // WAIT_TIMEOUT
        // Counts NtCreateSemaphore refuses: ERROR_INVALID_PARAMETER, NULL.
        for (initial, max) in [(2u32, 1u32), (0, 0), (-1i32 as u32, 1), (0, -1i32 as u32)] {
            set_last_error(0xdeadbeef);
            let bad = CreateSemaphoreW(&mut ctx, Ptr::new(0), initial, max, Ptr::new(0));
            assert!(bad.is_null(), "{initial} {max}");
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }
        assert!(CloseHandle(&mut ctx, h));
    });
}

/// ntdll/tests/rtl.c:3044-3052 (test_RtlInitializeCriticalSectionEx): a fresh section has
/// LockCount -1, RecursionCount 0, LockSemaphore NULL and SpinCount 0 (one processor);
/// kernel32/tests/sync.c:2996-3004: it can be entered, and DeleteCriticalSection leaves
/// DebugInfo NULL. (rtl.c's DebugInfo == ~0 check after initializing is left out: winapi's
/// sections have no debug info marker, which programs don't read.)
#[test]
fn delete_critical_section() {
    let mut ctx = context();
    let cs = 0x2000;
    for i in 0..6 {
        ctx.memory.write::<u32>(cs + 4 * i, 0x1111_1111);
    }
    assert!(InitializeCriticalSectionAndSpinCount(&mut ctx, cs, 4000));
    assert_eq!(ctx.memory.read::<u32>(cs + 4), u32::MAX); // LockCount
    assert_eq!(ctx.memory.read::<u32>(cs + 8), 0); // RecursionCount
    assert_eq!(ctx.memory.read::<u32>(cs + 16), 0); // LockSemaphore
    assert_eq!(ctx.memory.read::<u32>(cs + 20), 0); // SpinCount
    assert!(TryEnterCriticalSection(&mut ctx, cs));
    LeaveCriticalSection(&mut ctx, cs);
    ctx.memory.write::<u32>(cs, 0x1111_1111);
    DeleteCriticalSection(&mut ctx, cs);
    assert_eq!(ctx.memory.read::<u32>(cs), 0); // DebugInfo
}

// ---- pointers: virtual.c test_IsBadReadPtr (1744-1773), test_IsBadWritePtr,
// test_IsBadCodePtr

/// NULL with a size of 0 isn't bad, with 1 is; 0xdeadbeef (past guest memory here) is bad; a
/// stack variable isn't. (The checks on the guard page below the stack, 1768-1772, are left
/// out: guest memory has no page protection; IsBad*Ptr check bounds only.)
#[test]
fn is_bad_ptr() {
    let mut ctx = context();
    let ptr = 0xdeadbeef;
    let stackvar = crate::test_util::STACK - 16;
    for f in [IsBadReadPtr, IsBadWritePtr] {
        assert!(!f(&mut ctx, 0, 0));
        assert!(f(&mut ctx, 0, 1));
        assert!(!f(&mut ctx, ptr, 0));
        assert!(f(&mut ctx, ptr, 1));
        assert!(!f(&mut ctx, stackvar, 0));
        assert!(!f(&mut ctx, stackvar, 1));
    }
    assert!(IsBadCodePtr(&mut ctx, 0));
    assert!(IsBadCodePtr(&mut ctx, ptr));
    assert!(!IsBadCodePtr(&mut ctx, stackvar));
}

// ---- fiber local storage: fiber.c test_FiberLocalStorage (572-701),
// test_FiberLocalStorageCallback (705-739)

#[test]
fn fiber_local_storage_exports() {
    in_own_process(
        concat!(module_path!(), "::fiber_local_storage_exports"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A thread's FLS data exists once it has used FLS (fiber.c:441-449: RtlFlsGetValue
            // before any is STATUS_INVALID_PARAMETER): this thread sets one first.
            let first = FlsAlloc(&mut ctx, 0);
            assert!(FlsSetValue(&mut ctx, first, 1));
            // 576-580 freeing an unallocated index fails
            set_last_error(0xdeadbeef);
            assert!(!FlsFree(&mut ctx, 127));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            // 582-584 its value is NULL; 594-602 it can be set and read back, ERROR_SUCCESS
            assert_eq!(FlsGetValue(&mut ctx, 127), 0);
            assert!(FlsSetValue(&mut ctx, 127, 0x217));
            set_last_error(0xdeadbeef);
            assert_eq!(FlsGetValue(&mut ctx, 127), 0x217);
            assert_eq!(last_error(), 0);
            // 614-628 out of bounds: FlsFree fails; set/get fail with ERROR_INVALID_PARAMETER or
            // work
            set_last_error(0xdeadbeef);
            assert!(!FlsFree(&mut ctx, 128));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(0xdeadbeef);
            let ok = FlsSetValue(&mut ctx, 128, 0x217);
            assert!(ok || last_error() == ERROR_INVALID_PARAMETER);
            set_last_error(0xdeadbeef);
            let v = FlsGetValue(&mut ctx, 128);
            assert!(last_error() == ERROR_INVALID_PARAMETER || v == 0x217);
            // 631-656 index 0
            set_last_error(0xdeadbeef);
            assert_eq!(FlsGetValue(&mut ctx, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(0xdeadbeef);
            assert!(!FlsSetValue(&mut ctx, 0, 0xdeadbeef));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(0xdeadbeef);
            assert_eq!(FlsGetValue(&mut ctx, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            // 658-672 a new index
            let fls = FlsAlloc(&mut ctx, 0);
            assert!(fls != u32::MAX && fls != 0);
            assert_eq!(FlsGetValue(&mut ctx, fls), 0);
            set_last_error(0xdeadbeef);
            assert!(FlsSetValue(&mut ctx, fls, 0xdeadbeef));
            assert_eq!(last_error(), 0xdeadbeef);
            set_last_error(0xdeadbeef);
            assert_eq!(FlsGetValue(&mut ctx, fls), 0xdeadbeef);
            assert_eq!(last_error(), 0);
            assert!(FlsFree(&mut ctx, fls));
            // 674-686 after FlsFree: NULL, ERROR_SUCCESS; settable
            set_last_error(0xdeadbeef);
            assert_eq!(FlsGetValue(&mut ctx, fls), 0);
            assert_eq!(last_error(), 0);
            assert!(FlsSetValue(&mut ctx, fls, 0xdeadbabe));
            assert_eq!(FlsGetValue(&mut ctx, fls), 0xdeadbabe);
            // 688-699 the same index again, NULL or the old value
            let fls2 = FlsAlloc(&mut ctx, 0);
            assert_eq!(fls2, fls);
            set_last_error(0xdeadbeef);
            let v = FlsGetValue(&mut ctx, fls2);
            assert!(v == 0 || v == 0xdeadbabe);
            assert_eq!(last_error(), 0);
            assert!(FlsFree(&mut ctx, fls2));

            // test_FiberLocalStorageCallback (705-739): FlsFree calls the callback for a non-null
            // value, not for NULL.
            use crate::test_util::{CALLBACK_1, ON_CALLBACK};
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let seen = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_ctx, addr, args| {
                    seen.borrow_mut().push((addr, args[0]));
                }))
            });
            let fls = FlsAlloc(&mut ctx, CALLBACK_1);
            assert!(fls != u32::MAX);
            assert!(FlsSetValue(&mut ctx, fls, 0x1587));
            assert_eq!(FlsGetValue(&mut ctx, fls), 0x1587);
            assert!(FlsFree(&mut ctx, fls));
            assert_eq!(*calls.borrow(), [(CALLBACK_1, 0x1587)]);
            calls.borrow_mut().clear();
            let fls = FlsAlloc(&mut ctx, CALLBACK_1);
            assert!(FlsSetValue(&mut ctx, fls, 0));
            assert!(FlsFree(&mut ctx, fls));
            assert!(calls.borrow().is_empty());
        },
    );
}

// ---- locales: locale.c test_EnumSystemLocalesA (4495-4530), IsValidLocale (3180-3236),
// test_ConvertDefaultLocale (4308-4390)

#[test]
fn system_locales() {
    let mut ctx = context();
    use crate::test_util::{CALLBACK_1, ON_CALLBACK};
    let names = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = names.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            seen.borrow_mut().push(ctx.memory.read_str(args[0]));
            ctx.cpu.regs.eax = 1; // TRUE: go on
        }))
    });
    // 4506-4527: flags 0, LCID_INSTALLED, LCID_SUPPORTED: default sorts seen, no alternate
    // ones (the callback parses each name as hex: SORTIDFROMLCID == SORT_DEFAULT).
    for flags in [0, 1, 2] {
        names.borrow_mut().clear();
        assert!(EnumSystemLocalesA(&mut ctx, CALLBACK_1, flags));
        let got = names.borrow().clone();
        assert!(!got.is_empty(), "flags {flags}");
        for n in got {
            let lcid = u32::from_str_radix(&n, 16).unwrap();
            assert_eq!((lcid >> 16) & 0xf, 0, "{n}: an alternate sort");
        }
    }
    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    // 3188, 3219, 3227: LOCALE_NEUTRAL, LOCALE_SYSTEM_DEFAULT, LOCALE_USER_DEFAULT aren't valid;
    // 4658: an enumerated locale (00000409) is.
    assert!(!IsValidLocale(&mut ctx, 0, 0));
    assert!(!IsValidLocale(&mut ctx, 0x800, 0));
    assert!(!IsValidLocale(&mut ctx, 0x400, 0));
    assert!(IsValidLocale(&mut ctx, 0x409, 2));
    // 4327-4328, 4341-4342, 4378-4383: ConvertDefaultLocale
    let user = GetUserDefaultLCID(&mut ctx);
    for (src, want) in [
        (0x409, 0x409),
        (0x809, 0x809),
        (0x09, 0x409),
        (0x400, user),
        (0, user),
        (0xc00, user),
        (0x1000, user),
        (0x7f, 0x7f),
    ] {
        assert_eq!(ConvertDefaultLocale(&mut ctx, src), want, "{src:#x}");
    }
}

// ---- memory status: heap.c test_GlobalMemoryStatus (3612-3690)

#[test]
fn global_memory_status() {
    in_own_process(concat!(module_path!(), "::global_memory_status"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        // 3623-3626 dwLength 0: ERROR_INVALID_PARAMETER
        ctx.memory.write::<u32>(BUF, 0);
        set_last_error(0xdeadbeef);
        assert!(!GlobalMemoryStatusEx(&mut ctx, BUF));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        // 3627-3629 GlobalMemoryStatus leaves the last error
        set_last_error(0xdeadbeef);
        GlobalMemoryStatus(&mut ctx, 0x2000);
        assert_eq!(last_error(), 0xdeadbeef);
        ctx.memory.write::<u32>(BUF, 64);
        assert!(GlobalMemoryStatusEx(&mut ctx, BUF));
        GetSystemInfo(&mut ctx, 0x2800);
        let ex = |i: u32| ctx.memory.read::<u64>(BUF + 8 + 8 * i);
        let (load, total_phys, avail_phys) = (ctx.memory.read::<u32>(BUF + 4), ex(0), ex(1));
        let (total_pf, avail_pf, total_v, avail_v) = (ex(2), ex(3), ex(4), ex(5));
        // 3650, 3662: the load from the physical figures
        assert_eq!(load as u64, (total_phys - avail_phys) / (total_phys / 100));
        // 3655, 3667: the virtual range is GetSystemInfo's (HighestUserAddress -
        // LowestUserAddress + 1); 3669: no extended virtual memory
        let (lo, hi) = (
            ctx.memory.read::<u32>(0x2808),
            ctx.memory.read::<u32>(0x280c),
        );
        assert_eq!(total_v, (hi - lo) as u64 + 1);
        assert!(avail_v <= total_v);
        assert_eq!(ex(6), 0);
        // 3671-3687 MEMORYSTATUS. Its figures are not the Ex ones here (faked, issue 457:
        // Halo Trial refuses the clamped ones); Wine's rules for them still hold: the test
        // program isn't LARGE_ADDRESS_AWARE, so the physical ones are at most MAXLONG, the
        // total page file at most 0xfff7ffff (kernel32/heap.c GlobalMemoryStatus), free
        // physical + free page file below 2 GB (the Photoshop cut, a DWORD sum), and the load
        // Wine's formula over them (memory.c GlobalMemoryStatusEx).
        let m = |i: u32| ctx.memory.read::<u32>(0x2000 + 4 * i);
        assert_eq!(m(0), 32);
        assert!(m(2) <= 0x7fff_ffff && m(3) <= m(2));
        assert_eq!(m(1), (m(2) - m(3)) / (m(2) / 100));
        assert!(m(4) <= 0xfff7_ffff && m(5) <= m(4));
        assert!(m(3).wrapping_add(m(5)) < 0x8000_0000);
        let _ = (avail_pf, total_pf, load);
        // Issue 457: a free page file and no clamped figure (Halo Trial's hardware check).
        assert!(m(5) > 0 && m(3) < 0x7fff_ffff);
        assert_eq!(m(6) as u64, total_v);
        assert_eq!(m(7) as u64, avail_v);
    });
}

// ---- debugger.c test_unhandled_exception_filter (2449-2515), without a debug port

#[test]
fn unhandled_exception_filter() {
    in_own_process(
        concat!(module_path!(), "::unhandled_exception_filter"),
        || {
            use crate::test_util::{CALLBACK_1, ON_CALLBACK};
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let calls = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, _args| {
                    seen.set(seen.get() + 1);
                    ctx.cpu.regs.eax = 0; // test_unhandled_exception_filter_topfilter: CONTINUE_SEARCH
                }))
            });
            // EXCEPTION_RECORD { .ExceptionCode = 0xbeef } and EXCEPTION_POINTERS
            let (rec, ep) = (0x2000, 0x2100);
            for i in 0..20 {
                ctx.memory.write::<u32>(rec + 4 * i, 0);
            }
            ctx.memory.write::<u32>(rec, 0xbeef);
            ctx.memory.write::<u32>(ep, rec);
            ctx.memory.write::<u32>(ep + 4, 0);
            // winetest's main sets SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX
            // (include/wine/test.h)
            SetErrorMode(&mut ctx, 0x1 | 0x2);
            // 2486-2498: the top filter is called; EXCEPTION_EXECUTE_HANDLER
            let old = SetUnhandledExceptionFilter(&mut ctx, CALLBACK_1);
            assert_eq!(UnhandledExceptionFilter(&mut ctx, Ptr::new(ep)), 1);
            assert_eq!(calls.get(), 1);
            // 2500: SetUnhandledExceptionFilter returns the filter it replaces
            assert_eq!(SetUnhandledExceptionFilter(&mut ctx, 0), CALLBACK_1);
            // 2502-2507: a nested call: not called, EXCEPTION_CONTINUE_SEARCH
            calls.set(0);
            ctx.memory.write::<u32>(rec + 4, 0x10);
            assert_eq!(UnhandledExceptionFilter(&mut ctx, Ptr::new(ep)), 0);
            assert_eq!(calls.get(), 0);
            ctx.memory.write::<u32>(rec + 4, 0);
            // 2509-2512: no filter: EXCEPTION_EXECUTE_HANDLER
            assert_eq!(UnhandledExceptionFilter(&mut ctx, Ptr::new(ep)), 1);
            assert_eq!(calls.get(), 0);
            // Without SEM_NOGPFAULTERRORBOX Wine starts the AeDebug debugger; with none here
            // the search goes on (misc.rs, a "differs" fake).
            SetErrorMode(&mut ctx, 0);
            assert_eq!(UnhandledExceptionFilter(&mut ctx, Ptr::new(ep)), 0);
            assert_eq!(SetUnhandledExceptionFilter(&mut ctx, old), 0);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        },
    );
}

// ---- debugger.c test_OutputDebugString (2422-2440)

#[test]
fn output_debug_string() {
    let mut ctx = context();
    put_a(&mut ctx, 0x2000, b"test\0");
    set_last_error(0xdeadbeef);
    OutputDebugStringA(&mut ctx, Ptr::new(0x2000));
    assert_eq!(last_error(), 0xdeadbeef);
    set_last_error(0xdeadbeef);
    OutputDebugStringW(&mut ctx, Ptr::new(0));
    assert_eq!(last_error(), 0xdeadbeef);
}

/// A fresh directory of the test's own (in the host's temporary directory), made the current
/// one: relative Windows names resolve in it.
fn own_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32cov-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

// ---- file.c test_CopyFileW (911-952)

#[test]
fn copy_file_w() {
    in_own_process(concat!(module_path!(), "::copy_file_w"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let dir = own_dir("copyw");
        std::fs::write(dir.join("source"), b"").unwrap();
        std::fs::write(dir.join("dest"), b"").unwrap();
        put_w(&mut ctx, 0x2000, &w("source"));
        put_w(&mut ctx, 0x2100, &w("dest"));
        // 933-935 the destination exists: ERROR_FILE_EXISTS
        assert!(!CopyFileW(
            &mut ctx,
            Ptr::new(0x2000),
            Ptr::new(0x2100),
            true
        ));
        assert_eq!(last_error(), 80);
        // 937-941 overwriting: TRUE, ERROR_SUCCESS
        set_last_error(0xdeadbeef);
        assert!(CopyFileW(
            &mut ctx,
            Ptr::new(0x2000),
            Ptr::new(0x2100),
            false
        ));
        assert_eq!(last_error(), 0);
        // test_CopyFileA, file.c:700-703: copying a file to itself is ERROR_SHARING_VIOLATION
        put_a(&mut ctx, 0x2200, b"source\0");
        assert!(!CopyFileA(
            &mut ctx,
            Ptr::new(0x2200),
            Ptr::new(0x2200),
            false
        ));
        assert_eq!(last_error(), 32);
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

// ---- file.c test_CreateFileA (1302-1313): GetTempFileNameA makes the file; CREATE_NEW of it
// fails with ERROR_FILE_EXISTS (issue 494)

#[test]
fn create_new_existing_file() {
    in_own_process(
        concat!(module_path!(), "::create_new_existing_file"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("createnew");
            put_a(&mut ctx, 0x2000, b".\\\0");
            put_a(&mut ctx, 0x2100, b"pfx\0");
            // 1305-1306 GetTempFileNameA(unique 0) creates a file
            assert_ne!(GetTempFileNameA(&mut ctx, 0x2000, 0x2100, 0, 0x2200), 0);
            // 1308-1313
            set_last_error(0xdeadbeef);
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(0x2200),
                0x8000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_NEW),
                0x1000_0000, // FILE_FLAG_RANDOM_ACCESS
                0,
            );
            assert!(h.is_invalid());
            assert_eq!(last_error(), 80); // ERROR_FILE_EXISTS
            // A second GetTempFileNameA(unique 0) skips the existing name and makes another.
            assert_ne!(GetTempFileNameA(&mut ctx, 0x2000, 0x2100, 0, 0x2400), 0);
            assert_ne!(get_a(&ctx, 0x2200, 16), get_a(&ctx, 0x2400, 16));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- timer.c test_timer (25-50): SetWaitableTimer takes a positive due time (an absolute
// FILETIME) and a negative one (relative); NtSetTimer: an absolute time already past (the
// test's 10000, in 1601) fires at once, one in the future doesn't.

#[test]
fn waitable_timer_due_times() {
    in_own_process(
        concat!(module_path!(), "::waitable_timer_due_times"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let h = CreateWaitableTimerA(&mut ctx, 0, true, 0);
            assert!(!h.is_null());
            // 35-37 (and past: signalled at once)
            ctx.memory.write::<i64>(BUF, 10000);
            assert!(SetWaitableTimer(&mut ctx, h, BUF, 0x1f4, 0, 0, false));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
            // An hour from now (GetSystemTimeAsFileTime + 36e9): not yet.
            GetSystemTimeAsFileTime(&mut ctx, BUF);
            let now = ctx.memory.read::<i64>(BUF);
            ctx.memory.write::<i64>(BUF, now + 36_000_000_000);
            assert!(SetWaitableTimer(&mut ctx, h, BUF, 0, 0, 0, false));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102); // WAIT_TIMEOUT
            // 45-47 relative: an hour from now, not yet
            ctx.memory.write::<i64>(BUF, -36_000_000_000);
            assert!(SetWaitableTimer(&mut ctx, h, BUF, 0x1f4, 0, 0, false));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102);
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}

// ---- file.c test_LockFile (2292-2352)

#[test]
fn lock_file() {
    in_own_process(concat!(module_path!(), "::lock_file"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let dir = own_dir("lock");
        put_a(&mut ctx, 0x2000, b"lockfile\0");
        let h = CreateFileA(
            &mut ctx,
            Ptr::new(0x2000),
            0xc000_0000,
            0,
            Ptr::new(0),
            Ok(CreationDisposition::CREATE_ALWAYS),
            0,
            0,
        );
        assert!(!h.is_invalid());
        let h = h.to_raw();
        let lock = |ctx: &mut runtime::Context, o, n| LockFile(ctx, h, o, 0, n, 0);
        let unlock = |ctx: &mut runtime::Context, o, n| UnlockFile(ctx, h, o, 0, n, 0);
        // 2333-2334
        assert!(lock(&mut ctx, 0, 0));
        assert!(unlock(&mut ctx, 0, 0));
        // 2336-2340: a second unlock of 0,0 may succeed or not (limited_UnLockFile)
        let _ = unlock(&mut ctx, 0, 0);
        // 2342-2352
        assert!(lock(&mut ctx, 10, 20));
        assert!(!lock(&mut ctx, 12, 10)); // overlapping locks must fail
        assert!(!lock(&mut ctx, 5, 6));
        assert!(lock(&mut ctx, 5, 5)); // non-overlapping locks must succeed
        assert!(!unlock(&mut ctx, 10, 10));
        assert!(unlock(&mut ctx, 10, 20));
        assert!(!unlock(&mut ctx, 10, 20));
        assert!(unlock(&mut ctx, 5, 5));
        // 2354-2355
        assert!(lock(&mut ctx, 5, 5));
        assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

// ---- functions Wine's own tests don't check: expected values recorded under Wine by
// deusex-web tools/wineprobe/kernel32_k32cov.c (its header lists the output, quoted here).

/// "cmdline same_ptr=1 matches_W=1 nonempty=1": GetCommandLineA is the same string each call,
/// the ANSI form of GetCommandLineW's.
#[test]
fn get_command_line() {
    in_own_process(concat!(module_path!(), "::get_command_line"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        // The process's command line, as init_process lays it out: ANSI and UTF-16 copies.
        let cmd = "\"C:\\game\\demo.exe\" -window\0";
        put_a(&mut ctx, 0x2000, cmd.as_bytes());
        put_w(&mut ctx, 0x2400, &cmd.encode_utf16().collect::<Vec<_>>());
        lock().command_line = crate::kernel32::CommandLine {
            command_line_8: 0x2000,
            command_line_16: 0x2400,
        };
        let (a, b) = (GetCommandLineA(&mut ctx), GetCommandLineA(&mut ctx));
        assert_eq!(a, b);
        let text = ctx.memory.read_str(a);
        assert!(!text.is_empty());
        let wptr = GetCommandLineW(&mut ctx);
        let wide = ctx.memory.read_wstr(wptr).to_string_lossy();
        assert_eq!(text, wide);
    });
}

/// "SetHandleCount(17)=17 err=deadbeef (0)=0 (1000)=1000 (0xffffffff)=4294967295"
#[test]
fn set_handle_count() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert_eq!(SetHandleCount(&mut ctx, 17), 17);
    assert_eq!(last_error(), 0xdeadbeef);
    for n in [0, 1000, u32::MAX] {
        assert_eq!(SetHandleCount(&mut ctx, n), n);
    }
}

/// "GetLocalTime err=deadbeef", "local - FileTimeToLocalFileTime(utc) within 1s: 1",
/// "LocalFileTimeToFileTime ret=1 err=deadbeef roundtrip=1",
/// "LocalFileTimeToFileTime(0) ret=1 err=deadbeef out=430e234000 bias=480" (0 + bias minutes),
/// "LocalFileTimeToFileTime(max) ret=1 err=deadbeef out=43:e233fff" (wrapping).
#[test]
fn local_time_and_file_times() {
    let mut ctx = context();
    let (utc, local, ft_utc, ft_local, conv, back) =
        (0x2000, 0x2010, 0x2020, 0x2028, 0x2030, 0x2038);
    GetSystemTime(&mut ctx, Ptr::new(utc));
    set_last_error(0xdeadbeef);
    GetLocalTime(&mut ctx, Ptr::new(local));
    assert_eq!(last_error(), 0xdeadbeef);
    assert!(SystemTimeToFileTime(&mut ctx, utc, ft_utc));
    assert!(SystemTimeToFileTime(&mut ctx, local, ft_local));
    assert!(FileTimeToLocalFileTime(
        &mut ctx,
        Ptr::new(ft_utc),
        Ptr::new(conv)
    ));
    let d = ctx.memory.read::<u64>(ft_local) as i64 - ctx.memory.read::<u64>(conv) as i64;
    assert!(d.abs() < 10_000_000, "{d}");
    set_last_error(0xdeadbeef);
    assert!(LocalFileTimeToFileTime(&mut ctx, conv, back));
    assert_eq!(last_error(), 0xdeadbeef);
    assert_eq!(ctx.memory.read::<u64>(back), ctx.memory.read::<u64>(ft_utc));
    // Bias in minutes (UTC = local + bias): GetTimeZoneInformation's first field.
    GetTimeZoneInformation(&mut ctx, Ptr::new(0x2100));
    let bias = ctx.memory.read::<i32>(0x2100) as i64;
    for (local_ft, want) in [
        (0u64, (bias * 600_000_000) as u64),
        (u64::MAX, u64::MAX.wrapping_add((bias * 600_000_000) as u64)),
    ] {
        ctx.memory.write::<u64>(0x2040, local_ft);
        set_last_error(0xdeadbeef);
        assert!(LocalFileTimeToFileTime(&mut ctx, 0x2040, 0x2048));
        assert_eq!(last_error(), 0xdeadbeef);
        assert_eq!(ctx.memory.read::<u64>(0x2048), want);
    }
}

/// "DisableThreadLibraryCalls(exe)=1 ... (kernel32)=1 err=deadbeef ... (NULL)=0 err=7e
/// ... (bogus)=0 err=7e"
#[test]
fn disable_thread_library_calls() {
    in_own_process(
        concat!(module_path!(), "::disable_thread_library_calls"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().dlls.register_module("kernel32");
            put_a(&mut ctx, 0x2000, b"kernel32.dll\0");
            let k32 = GetModuleHandleA(&mut ctx, Ptr::new(0x2000));
            assert!(k32 != 0);
            set_last_error(0xdeadbeef);
            assert!(DisableThreadLibraryCalls(&mut ctx, k32));
            assert_eq!(last_error(), 0xdeadbeef);
            for bad in [0, 0x1234_0000] {
                set_last_error(0xdeadbeef);
                assert!(!DisableThreadLibraryCalls(&mut ctx, bad));
                assert_eq!(last_error(), 126);
            }
        },
    );
}

/// "HeapCompact(process)=0 err=deadbeef", "HeapCompact(new growable)=0 err=deadbeef"
#[test]
fn heap_compact() {
    in_own_process(concat!(module_path!(), "::heap_compact"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        let heap = GetProcessHeap(&mut ctx);
        set_last_error(0xdeadbeef);
        assert_eq!(HeapCompact(&mut ctx, heap, 0), 0);
        assert_eq!(last_error(), 0xdeadbeef);
    });
}

/// "GetPriorityClass(self)=20 err=deadbeef", "GetPriorityClass(bogus)=0 err=6",
/// "SetPriorityClass(self, HIGH)=1 err=deadbeef now=80", "SetPriorityClass(self, bad)=0
/// err=57", "SetPriorityClass(bogus)=0 err=6"
#[test]
fn priority_class() {
    in_own_process(concat!(module_path!(), "::priority_class"), || {
        let mut ctx = context();
        let me = GetCurrentProcess(&mut ctx);
        set_last_error(0xdeadbeef);
        assert_eq!(GetPriorityClass(&mut ctx, me), 0x20);
        assert_eq!(last_error(), 0xdeadbeef);
        assert_eq!(GetPriorityClass(&mut ctx, 0x1234), 0);
        assert_eq!(last_error(), 6);
        set_last_error(0xdeadbeef);
        assert!(SetPriorityClass(&mut ctx, me, 0x80));
        assert_eq!(last_error(), 0xdeadbeef);
        assert_eq!(GetPriorityClass(&mut ctx, me), 0x80);
        assert!(!SetPriorityClass(&mut ctx, me, 0x12345));
        assert_eq!(last_error(), 0x57);
        assert!(SetPriorityClass(&mut ctx, me, 0x20));
        assert!(!SetPriorityClass(&mut ctx, 0x1234, 0x20));
        assert_eq!(last_error(), 6);
    });
}

/// "IsDebuggerPresent=0 err=deadbeef"
#[test]
fn is_debugger_present() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert!(!IsDebuggerPresent(&mut ctx));
    assert_eq!(last_error(), 0xdeadbeef);
}

/// "GetVersionExW ret=1 err=deadbeef same_as_A=1 ... csd0=0 platform=2",
/// "GetVersionExW(size-1) ret=0 err=deadbeef", "GetVersionExW(size+1) ret=0 err=deadbeef",
/// "GetVersionExW(EX) ret=1 err=deadbeef sp=0.0 suite=0 product=1 reserved=cc",
/// "GetVersionExA(size+1) ret=0 err=7a"
#[test]
fn get_version_ex() {
    let mut ctx = context();
    let (wp, ap) = (0x2000, 0x2400);
    put_a(&mut ctx, wp, &[0xcc; 284]);
    ctx.memory.write::<u32>(wp, 276);
    set_last_error(0xdeadbeef);
    assert!(GetVersionExW(&mut ctx, wp));
    assert_eq!(last_error(), 0xdeadbeef);
    ctx.memory.write::<u32>(ap, 148);
    assert!(GetVersionExA(&mut ctx, Ptr::new(ap)));
    for i in 1..5 {
        assert_eq!(
            ctx.memory.read::<u32>(wp + 4 * i),
            ctx.memory.read::<u32>(ap + 4 * i)
        );
    }
    assert_eq!(ctx.memory.read::<u32>(wp), 276); // (the size isn't rewritten)
    // matches_GetVersion=1: GetVersion's low bytes are GetVersionExW's major and minor.
    let v = GetVersion(&mut ctx);
    assert_eq!(v & 0xff, ctx.memory.read::<u32>(wp + 4));
    assert_eq!((v >> 8) & 0xff, ctx.memory.read::<u32>(wp + 8));
    assert_eq!(ctx.memory.read::<u32>(wp + 16), 2); // platform
    assert_eq!(ctx.memory.read::<u16>(wp + 20), 0); // szCSDVersion[0]
    for size in [275, 277] {
        ctx.memory.write::<u32>(wp, size);
        set_last_error(0xdeadbeef);
        assert!(!GetVersionExW(&mut ctx, wp));
        assert_eq!(last_error(), 0xdeadbeef);
    }
    put_a(&mut ctx, wp, &[0xcc; 284]);
    ctx.memory.write::<u32>(wp, 284);
    set_last_error(0xdeadbeef);
    assert!(GetVersionExW(&mut ctx, wp));
    assert_eq!(last_error(), 0xdeadbeef);
    assert_eq!(get_a(&ctx, wp + 276, 8), [0, 0, 0, 0, 0, 0, 1, 0xcc]);
    ctx.memory.write::<u32>(ap, 149);
    set_last_error(0xdeadbeef);
    assert!(!GetVersionExA(&mut ctx, Ptr::new(ap)));
    assert_eq!(last_error(), 0x7a);
}

/// tools/wineprobe/kernel32_version.c: Wine's GetVersion and GetVersionExA for each of its
/// version names (HKCU\Software\Wine Version), the per-title override (osversion.rs).
#[test]
fn version_override() {
    in_own_process(concat!(module_path!(), "::version_override"), || {
        // name, GetVersion, major.minor.build, platform, szCSDVersion, sp major, suite, product
        let rows: &[(&str, u32, [u32; 4], &str, u16, u16, u8)] = &[
            ("win95", 0xc0000004, [4, 0, 67109814, 1], "", 0, 0, 0),
            ("win98", 0xc0000a04, [4, 10, 67766446, 1], " A ", 0, 0, 0),
            ("winme", 0xc0005a04, [4, 90, 73010104, 1], " ", 0, 0, 0),
            (
                "nt40",
                0x05650004,
                [4, 0, 1381, 2],
                "Service Pack 6a",
                6,
                0,
                1,
            ),
            (
                "win2k",
                0x08930005,
                [5, 0, 2195, 2],
                "Service Pack 4",
                4,
                0,
                1,
            ),
            (
                "winxp",
                0x0a280105,
                [5, 1, 2600, 2],
                "Service Pack 3",
                3,
                0x100,
                1,
            ),
            (
                "vista",
                0x17720006,
                [6, 0, 6002, 2],
                "Service Pack 2",
                2,
                0x100,
                1,
            ),
            (
                "win7",
                0x1db10106,
                [6, 1, 7601, 2],
                "Service Pack 1",
                1,
                0x100,
                3,
            ),
            (
                "win2k8r2",
                0x1db10106,
                [6, 1, 7601, 2],
                "Service Pack 1",
                1,
                0x100,
                1,
            ),
            ("win8", 0x23f00206, [6, 2, 9200, 2], "", 0, 0x100, 1),
            ("win81", 0x23f00206, [6, 2, 9200, 2], "", 0, 0x100, 1),
            ("win10", 0x23f00206, [6, 2, 9200, 2], "", 0, 0x100, 1),
        ];
        let mut ctx = context();
        let ap = 0x2000;
        for &(name, gv, nums, csd, sp, suite, product) in rows {
            osversion::set_for_test(Some(osversion::by_name(name).unwrap()));
            assert_eq!(GetVersion(&mut ctx), gv, "{name}");
            put_a(&mut ctx, ap, &[0; 156]);
            ctx.memory.write::<u32>(ap, 156);
            assert!(GetVersionExA(&mut ctx, Ptr::new(ap)));
            for (i, &n) in nums.iter().enumerate() {
                assert_eq!(ctx.memory.read::<u32>(ap + 4 + 4 * i as u32), n, "{name}");
            }
            let mut want = csd.as_bytes().to_vec();
            want.push(0);
            assert_eq!(get_a(&ctx, ap + 20, want.len()), want, "{name}");
            assert_eq!(ctx.memory.read::<u16>(ap + 148), sp, "{name}");
            assert_eq!(ctx.memory.read::<u16>(ap + 150), 0, "{name}");
            assert_eq!(ctx.memory.read::<u16>(ap + 152), suite, "{name}");
            assert_eq!(ctx.memory.read::<u8>(ap + 154), product, "{name}");
            // GetVersionExW agrees (GetVersionExA is built from it in Wine).
            let wp = 0x2400;
            put_a(&mut ctx, wp, &[0; 284]);
            ctx.memory.write::<u32>(wp, 284);
            assert!(GetVersionExW(&mut ctx, wp));
            for (i, &n) in nums.iter().enumerate() {
                assert_eq!(ctx.memory.read::<u32>(wp + 4 + 4 * i as u32), n, "{name}");
            }
            let csd_w: Vec<u16> = csd.encode_utf16().chain([0]).collect();
            assert_eq!(get_w(&ctx, wp + 20, csd_w.len()), csd_w, "{name}");
            assert_eq!(ctx.memory.read::<u16>(wp + 280), suite, "{name}");
            assert_eq!(ctx.memory.read::<u8>(wp + 282), product, "{name}");
        }
        // Wine's names are matched without case (wcsicmp); an unknown one is no entry.
        assert!(osversion::by_name("WinXP").is_some());
        assert!(osversion::by_name("win12").is_none());
    });
}

/// "SetErrorMode initial=0 then=1 then=3 then=0"
#[test]
fn set_error_mode() {
    in_own_process(concat!(module_path!(), "::set_error_mode"), || {
        let mut ctx = context();
        let o1 = SetErrorMode(&mut ctx, 1);
        let o2 = SetErrorMode(&mut ctx, 3);
        let o3 = SetErrorMode(&mut ctx, 0);
        let o4 = SetErrorMode(&mut ctx, o1);
        assert_eq!((o1, o2, o3, o4), (0, 1, 3, 0));
    });
}

/// "GetFileInformationByHandle ret=1 err=deadbeef attr=20 size=0:5 links=1",
/// "GetFileInformationByHandle(bogus) ret=0 err=6", "GetFileAttributesW(file)=20",
/// "(dir)=10", "(missing)=ffffffff err=2", "(missing dir)=ffffffff err=3",
/// "SetFileAttributesW(file, RO)=1 err=deadbeef now=21", "(file, NORMAL)=1 ... now=20",
/// "SetFileAttributesW(missing)=0 err=2"
#[test]
fn file_attributes_and_information() {
    in_own_process(
        concat!(module_path!(), "::file_attributes_and_information"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("attrs");
            std::fs::create_dir(dir.join("k32dir")).unwrap();
            put_w(&mut ctx, 0x2000, &w("k32file"));
            let h = CreateFileW(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!h.is_invalid());
            put_a(&mut ctx, 0x2100, b"hello");
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(0x2100),
                    5,
                    Ptr::new(0x2110),
                    Ptr::new(0)
                ),
                1
            );
            put_a(&mut ctx, BUF, &[0xcc; 52]);
            set_last_error(0xdeadbeef);
            assert!(GetFileInformationByHandle(&mut ctx, h, Ptr::new(BUF)));
            assert_eq!(last_error(), 0xdeadbeef);
            let field = |i: u32| ctx.memory.read::<u32>(BUF + i);
            assert_eq!((field(0), field(32), field(36), field(40)), (0x20, 0, 5, 1));
            set_last_error(0xdeadbeef);
            assert!(!GetFileInformationByHandle(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234),
                Ptr::new(BUF)
            ));
            assert_eq!(last_error(), 6);
            assert!(CloseHandle(&mut ctx, h));
            let attrs = |ctx: &mut runtime::Context, name: &str| {
                put_w(ctx, 0x2200, &w(name));
                set_last_error(0xdeadbeef);
                (GetFileAttributesW(ctx, Ptr::new(0x2200)), last_error())
            };
            assert_eq!(attrs(&mut ctx, "k32file"), (0x20, 0xdeadbeef));
            assert_eq!(attrs(&mut ctx, "k32dir"), (0x10, 0xdeadbeef));
            assert_eq!(attrs(&mut ctx, "k32missing"), (u32::MAX, 2));
            assert_eq!(attrs(&mut ctx, "k32nodir\\x"), (u32::MAX, 3));
            let set = |ctx: &mut runtime::Context, name: &str, a: u32| {
                put_w(ctx, 0x2200, &w(name));
                set_last_error(0xdeadbeef);
                (SetFileAttributesW(ctx, Ptr::new(0x2200), a), last_error())
            };
            assert_eq!(set(&mut ctx, "k32file", 1), (true, 0xdeadbeef));
            assert_eq!(attrs(&mut ctx, "k32file").0, 0x21);
            assert_eq!(set(&mut ctx, "k32file", 0x80), (true, 0xdeadbeef));
            assert_eq!(attrs(&mut ctx, "k32file").0, 0x20);
            assert_eq!(set(&mut ctx, "k32missing", 0x80), (false, 2));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

/// Issues 0506-0508 (wtrace replay divergences), expected values recorded under Wine 12 by
/// deusex-web tools/wineprobe/kernel32_wtrace_0506_0508.c (.wine.txt):
/// - GetStringTypeA(CT_CTYPE1) of "Aa0 !\t\x80\xe9\xff" (cp1252) carries C1_DEFINED (0x200);
/// - SetThreadExecutionState starts at 7 and returns the previous state; a state with
///   ES_CONTINUOUS is kept against a call without it (Wine: ntdll/unix/system.c);
/// - GetProfileIntA of a missing key is the default with the last error cleared; a missing
///   private file leaves ERROR_FILE_NOT_FOUND; values parse as RtlUnicodeStringToInteger base 0.
#[test]
fn wtrace_0506_0508() {
    in_own_process(concat!(module_path!(), "::wtrace_0506_0508"), || {
        let mut ctx = context();
        put_a(&mut ctx, 0x1000, b"Aa0 !\t\x80\xe9\xff");
        set_last_error(0xdead_beef);
        assert!(GetStringTypeA(
            &mut ctx,
            0x409,
            1,
            Ptr::new(0x1000),
            9,
            Ptr::new(BUF)
        ));
        assert_eq!(last_error(), 0xdead_beef);
        assert_eq!(
            get_w(&ctx, BUF, 9),
            [
                0x381, 0x382, 0x284, 0x248, 0x210, 0x268, 0x200, 0x302, 0x302
            ]
        );

        for (flags, prev) in [
            (0x8000_0001u32, 7u32),
            (0x0000_0002, 0x8000_0001),
            (0x8000_0000, 0x8000_0001),
            (0x0000_0001, 0x8000_0000),
            (0x0000_0040, 0x8000_0000),
            (0x8000_0003, 0x8000_0000),
        ] {
            assert_eq!(SetThreadExecutionState(&mut ctx, flags), prev, "{flags:#x}");
        }

        put_a(&mut ctx, 0x1100, b"NoSuchSection\0");
        put_a(&mut ctx, 0x1200, b"NoSuchKey\0");
        set_last_error(0xdead_beef);
        assert_eq!(GetProfileIntA(&mut ctx, 0x1100, 0x1200, 37), 37);
        assert_eq!(last_error(), 0);

        // A missing file in an existing directory: ERROR_FILE_NOT_FOUND; in a missing
        // directory: ERROR_PATH_NOT_FOUND.
        for (path, err) in [
            (&b"no_such_probe_int.ini\0"[..], 2),
            (&b"no_such_probe_dir\\probe_int.ini\0"[..], 3),
        ] {
            put_a(&mut ctx, 0x1300, path);
            set_last_error(0xdead_beef);
            assert_eq!(
                GetPrivateProfileIntA(&mut ctx, 0x1100, 0x1200, 5, 0x1300),
                5
            );
            assert_eq!(last_error(), err);
        }
    });
    for (v, want) in [
        ("-1", u32::MAX),
        ("1", 1),
        ("+1", 1),
        ("4294967296", 0),
        ("4294967297", 1),
        ("-4294967297", u32::MAX),
        ("42A94967297", 42),
        ("B4294967297", 0),
        ("0x1F", 31),
        ("0b101", 5),
        ("0o17", 15),
        ("  12", 12),
        ("\t7", 7),
        ("", 9),
        ("abc", 0),
        ("0x", 0),
        // PROFILE_CopyEntry: matching surrounding quotes go; a buffer of 30 keeps 29 units.
        ("\"5\"", 5),
        ("'0x10'", 16),
        ("\"7", 0),
        ("123456789012345678901234567891", 1849262357),
    ] {
        assert_eq!(profile_int(Some(v), 9) as u32, want, "{v:?}");
    }
}

// provenance: wine-data dlls/kernel32/tests/locale.c test_CompareStringA, comparestringa_data; matrix is a Wine-run output (LGPL-2.1-or-later)
// ---- CompareString (Wine: dlls/kernel32/tests/locale.c, and a Wine 12 probe)

const CSTR_LESS: i32 = 1;
const CSTR_EQ: i32 = 2;
const CSTR_GREATER: i32 = 3;
const LOCALE_SYSTEM_DEFAULT: u32 = 0x800;

/// CompareStringA of two byte strings with explicit lengths (-1: nul-terminated).
fn cmp_a(
    ctx: &mut runtime::Context,
    lcid: u32,
    flags: u32,
    a: &[u8],
    la: i32,
    b: &[u8],
    lb: i32,
) -> i32 {
    let (pa, pb) = (0x4000u32, 0x4800u32);
    put_a(ctx, pa, &[a, &[0]].concat());
    put_a(ctx, pb, &[b, &[0]].concat());
    CompareStringA(ctx, lcid, flags, Ptr::new(pa), la, Ptr::new(pb), lb)
}

/// locale.c comparestringa_data (1831-1885) through test_CompareStringA's loop (1902-1911):
/// the result, and the last error (0xdeadbeef untouched on success).
#[test]
fn compare_string_a_data() {
    let mut ctx = context();
    const SORT_STRINGSORT: u32 = 0x1000;
    const NORM_IGNORESYMBOLS: u32 = 4;
    let d = LOCALE_SYSTEM_DEFAULT;
    #[rustfmt::skip]
    let rows: &[(u32, &[u8], i32, &[u8], i32, i32, u32)] = &[
        (0, b"EndDialog", -1, b"_Property", -1, CSTR_GREATER, 0),
        (0, b"osp_vba.sreg0070", -1, b"_IEWWBrowserComp", -1, CSTR_GREATER, 0),
        (0, b"r", -1, b"\\", -1, CSTR_GREATER, 0),
        (0, b"osp_vba.sreg0031", -1, b"OriginalDatabase", -1, CSTR_GREATER, 0),
        (0, b"AAA", -1, b"aaa", -1, CSTR_GREATER, 0),
        (0, b"AAA", -1, b"aab", -1, CSTR_LESS, 0),
        (0, b"AAA", -1, b"Aab", -1, CSTR_LESS, 0),
        (0, b".AAA", -1, b"Aab", -1, CSTR_LESS, 0),
        (0, b".AAA", -1, b"A.ab", -1, CSTR_LESS, 0),
        (0, b"aa", -1, b"AB", -1, CSTR_LESS, 0),
        (0, b"aa", -1, b"Aab", -1, CSTR_LESS, 0),
        (0, b"aB", -1, b"Aab", -1, CSTR_GREATER, 0),
        (0, b"Ba", -1, b"bab", -1, CSTR_LESS, 0),
        (0, b"{100}{83}{71}{71}{71}", -1, b"Global_DataAccess_JRO", -1, CSTR_LESS, 0),
        (0, b"a", -1, b"{", -1, CSTR_GREATER, 0),
        (0, b"A", -1, b"{", -1, CSTR_GREATER, 0),
        (0, b"3.5", 0, b"4.0", -1, CSTR_LESS, 0),
        (0, b"3.5", -1, b"4.0", -1, CSTR_LESS, 0),
        (0, b"3.520.4403.2", -1, b"4.0.2927.10", -1, CSTR_LESS, 0),
        (0, b"-o", -1, b"/m", -1, CSTR_GREATER, 0),
        (0, b"/m", -1, b"-o", -1, CSTR_LESS, 0),
        (SORT_STRINGSORT, b"-o", -1, b"/m", -1, CSTR_LESS, 0),
        (SORT_STRINGSORT, b"/m", -1, b"-o", -1, CSTR_GREATER, 0),
        (0, b"'o", -1, b"/m", -1, CSTR_GREATER, 0),
        (0, b"/m", -1, b"'o", -1, CSTR_LESS, 0),
        (SORT_STRINGSORT, b"'o", -1, b"/m", -1, CSTR_LESS, 0),
        (SORT_STRINGSORT, b"/m", -1, b"'o", -1, CSTR_GREATER, 0),
        (0, b"aLuZkUtZ", 8, b"aLuZkUtZ\0", 9, CSTR_EQ, 0),
        (0, b"aLuZkUtZ", 7, b"aLuZkUtZ\0A", 10, CSTR_LESS, 0),
        (0, b"a-\0", 3, b"a\0\0", 3, CSTR_GREATER, 0),
        (0, b"a'\0", 3, b"a\0\0", 3, CSTR_GREATER, 0),
        (SORT_STRINGSORT, b"a-\0", 3, b"a\0\0", 3, CSTR_GREATER, 0),
        (SORT_STRINGSORT, b"a'\0", 3, b"a\0\0", 3, CSTR_GREATER, 0),
        (NORM_IGNORESYMBOLS, b"a.\0", 3, b"a\0\0", 3, CSTR_EQ, 0),
        (NORM_IGNORESYMBOLS, b"a \0", 3, b"a\0\0", 3, CSTR_EQ, 0),
        (0, b"a", 1, b"a\0\0\0", 4, CSTR_EQ, 0),
        (0, b"a\0", 2, b"a\0\0\0", 4, CSTR_EQ, 0),
        (0, b"a\0\0\0", 4, b"a", 1, CSTR_EQ, 0),
        (0, b"a\0\0\0", 4, b"a\0", 2, CSTR_EQ, 0),
        (0, b"a", 1, b"a\0x\0", 4, CSTR_LESS, 0),
        (0, b"a\0", 2, b"a\0x\0", 4, CSTR_LESS, 0),
        (0, b"a\0x\0", 4, b"a", 1, CSTR_GREATER, 0),
        (0, b"a\0x\0", 4, b"a\0", 2, CSTR_GREATER, 0),
        (0x4000_0000, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0), // LOCALE_USE_CP_ACP
        (0x10, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0),        // LINGUISTIC_IGNORECASE
        (0x20, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0),        // LINGUISTIC_IGNOREDIACRITIC
        (0x10000, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0),     // NORM_IGNOREKANATYPE
        (2, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0),           // NORM_IGNORENONSPACE
        (0x20000, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0),     // NORM_IGNOREWIDTH
        (0x0800_0000, b"NULL", -1, b"NULL", -1, CSTR_EQ, 0), // NORM_LINGUISTIC_CASING
        (8, b"NULL", -1, b"NULL", -1, 0, ERROR_INVALID_FLAGS), // SORT_DIGITSASNUMBERS
    ];
    for (i, &(flags, a, la, b, lb, want, le)) in rows.iter().enumerate() {
        set_last_error(0xdeadbeef);
        let got = cmp_a(&mut ctx, d, flags, a, la, b, lb);
        assert_eq!(got, want, "row {i}");
        assert_eq!(
            last_error(),
            if got != 0 { 0xdeadbeef } else { le },
            "row {i}"
        );
    }
}

/// locale.c test_CompareStringA 1913-2034, the en-US and default-locale checks (the French
/// rows run with fr-FR's LCID, which Wine sorts with the default sort as well; the Polish
/// rows need code page 1250, which winapi doesn't model: left out).
#[test]
fn compare_string_a() {
    let mut ctx = context();
    let fr = 0x40c;
    let us = 0x409;
    let sd = LOCALE_SYSTEM_DEFAULT;
    let ud = LOCALE_USER_DEFAULT;
    const IC: u32 = 1; // NORM_IGNORECASE
    const SS: u32 = 0x1000; // SORT_STRINGSORT
    #[rustfmt::skip]
    let rows: &[(u32, u32, &[u8], i32, &[u8], i32, i32)] = &[
        (fr, IC, b"Salut", -1, b"Salute", -1, CSTR_LESS),
        (fr, IC, b"Salut", -1, b"SaLuT", -1, CSTR_EQ),
        (fr, IC, b"Salut", -1, b"hola", -1, CSTR_GREATER),
        (fr, IC, b"haha", -1, b"hoho", -1, CSTR_LESS),
        (us, IC, b"haha", -1, b"hoho", -1, CSTR_LESS),
        (us, IC, b"haha", -1, b"hoho", 0, CSTR_GREATER),
        (us, IC, b"Salut", 5, b"saLuT", -1, CSTR_EQ),
        (sd, 0, b"'o", -1, b"-o", -1, CSTR_LESS),
        (sd, SS, b"'o", -1, b"-o", -1, CSTR_LESS),
        (sd, 0, b"'", -1, b"-", -1, CSTR_LESS),
        (sd, SS, b"'", -1, b"-", -1, CSTR_LESS),
        (sd, 0, b"`o", -1, b"/m", -1, CSTR_GREATER),
        (sd, 0, b"/m", -1, b"`o", -1, CSTR_LESS),
        (sd, SS, b"`o", -1, b"/m", -1, CSTR_GREATER),
        (sd, SS, b"/m", -1, b"`o", -1, CSTR_LESS),
        (sd, 0, b"`o", -1, b"-m", -1, CSTR_LESS),
        (sd, 0, b"-m", -1, b"`o", -1, CSTR_GREATER),
        (sd, SS, b"`o", -1, b"-m", -1, CSTR_GREATER),
        (sd, SS, b"-m", -1, b"`o", -1, CSTR_LESS),
        (us, 0, b"a\0b", -1, b"a", -1, CSTR_EQ),
        (us, IC | 0x4000_0000, b"#", -1, b".", -1, CSTR_LESS),
        (us, IC, b"_", -1, b".", -1, CSTR_GREATER),
        // ABC_EE / ABC_FF (code page 1252, not UTF-8)
        (ud, 0, b"ABC\0\xee", 3, b"ABC\0\xff", 3, CSTR_EQ),
        (ud, 0, b"ABC\0\xee", 5, b"ABC\0\xff", 3, CSTR_GREATER),
        (ud, 0, b"ABC\0\xee", 3, b"ABC\0\xff", 5, CSTR_LESS),
        (ud, 0, b"ABC\0\xee", 5, b"ABC\0\xff", 5, CSTR_LESS),
        (ud, 0, b"ABC\0\xff", 5, b"ABC\0\xee", 5, CSTR_GREATER),
    ];
    for (i, &(lcid, flags, a, la, b, lb, want)) in rows.iter().enumerate() {
        assert_eq!(cmp_a(&mut ctx, lcid, flags, a, la, b, lb), want, "row {i}");
    }
    // "WinXP handles embedded NULLs differently": LESS_THAN or EQUAL.
    let r = cmp_a(&mut ctx, ud, 0, b"aLuZkUtZ", 8, b"aLuZkUtZ\0A", 10);
    assert!(r == CSTR_LESS || r == CSTR_EQ);
    let r = cmp_a(&mut ctx, ud, 0, b"aLu\0ZkUtZ", 8, b"aLu\0ZkUtZ\0A", 10);
    assert!(r == CSTR_LESS || r == CSTR_EQ);
    // "a\0b" (4) vs "a" (2): EQUAL, or GREATER_THAN (win2k).
    let r = cmp_a(&mut ctx, us, 0, b"a\0b", 4, b"a", 2);
    assert!(r == CSTR_EQ || r == CSTR_GREATER);
    assert_ne!(cmp_a(&mut ctx, us, 0, b"\x02", 2, b"\x01", 2), CSTR_EQ);
    // 256 'a's against themselves: EQUAL, the last error untouched.
    let a = [b'a'; 256];
    set_last_error(0xdeadbeef);
    assert_eq!(cmp_a(&mut ctx, us, 0, &a, 256, &a, 256), CSTR_EQ);
    assert_eq!(last_error(), 0xdeadbeef);
}

/// locale.c test_CompareStringA 1960-1970 and 1991-1992: lstrcmpA/lstrcmpiA.
#[test]
fn lstrcmp_a() {
    let mut ctx = context();
    put_a(&mut ctx, 0x4000, b"\0");
    put_a(&mut ctx, 0x4100, b"\0");
    let p = Ptr::<u8>::new;
    assert_eq!(lstrcmpA(&mut ctx, p(0x4000), p(0x4100)), 0);
    assert_eq!(lstrcmpA(&mut ctx, p(0), p(0)), 0);
    assert_eq!(lstrcmpA(&mut ctx, p(0x4000), p(0)), 1);
    assert_eq!(lstrcmpA(&mut ctx, p(0), p(0x4000)), -1);
    put_a(&mut ctx, 0x4200, b"#\0");
    put_a(&mut ctx, 0x4300, b".\0");
    assert_eq!(lstrcmpiA(&mut ctx, p(0x4200), p(0x4300)), -1);
}

/// tools/wineprobe/kernel32_comparestring.c (deusex-web): CompareStringW over every pair of
/// 92 strings (testdata/comparestring.units: punctuation, case, accents and combining marks,
/// ligatures and their expansions, digits, kana, hangul jamo, CJK, PUA, other scripts) for 10
/// flag sets, and CompareStringA over every pair of single bytes 0x20-0xff for 2, recorded
/// under Wine 12.0-rc1 by tools/wine_probe.py (testdata/comparestring.wine: its provenance
/// lines, then '<' '=' '>' per pair).
#[test]
fn compare_string_wine_matrix() {
    let mut ctx = context();
    let units: Vec<Vec<u16>> = include_str!("testdata/comparestring.units")
        .lines()
        .map(|l| {
            l.split_whitespace()
                .map(|h| u16::from_str_radix(h, 16).unwrap())
                .collect()
        })
        .collect();
    assert_eq!(units.len(), 92);
    let (pa, pb) = (0x4000u32, 0x4800u32);
    let mut checked = 0;
    let data = include_str!("testdata/comparestring.wine");
    // Provenance (deusex-web tools/wine_probe.py's header): Wine 12.0-rc1, with its builtin
    // kernelbase.dll (where CompareStringW lives) loaded.
    let mut head = data.lines().take_while(|l| l.starts_with('#'));
    assert_eq!(head.next(), Some("# wine: wine-12.0-rc1"));
    assert!(
        head.any(|l| l.starts_with("# kernelbase: ")
            && l.contains("system32\\\\kernelbase.dll")
            && l.ends_with(": builtin")),
        "kernelbase.dll loaded as Wine 12's builtin"
    );
    for line in data.lines().filter(|l| !l.starts_with('#')) {
        let mut f = line.splitn(3, ' ');
        let (kind, flags, res) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
        let flags = u32::from_str_radix(flags, 16).unwrap();
        let mut res = res.bytes();
        let want = |c: u8| match c {
            b'<' => CSTR_LESS,
            b'=' => CSTR_EQ,
            b'>' => CSTR_GREATER,
            _ => panic!("bad result {c}"),
        };
        if kind == "W" {
            for a in &units {
                for b in &units {
                    let w = want(res.next().unwrap());
                    put_w(&mut ctx, pa, a);
                    put_w(&mut ctx, pb, b);
                    let got = CompareStringW(
                        &mut ctx,
                        0x409,
                        flags,
                        Ptr::new(pa),
                        a.len() as i32,
                        Ptr::new(pb),
                        b.len() as i32,
                    );
                    assert_eq!(got, w, "W flags {flags:x}: {a:04x?} vs {b:04x?}");
                    checked += 1;
                }
            }
        } else {
            for i in 0x20u8..=0xff {
                for j in 0x20u8..=0xff {
                    let w = want(res.next().unwrap());
                    put_a(&mut ctx, pa, &[i]);
                    put_a(&mut ctx, pb, &[j]);
                    let got =
                        CompareStringA(&mut ctx, 0x409, flags, Ptr::new(pa), 1, Ptr::new(pb), 1);
                    assert_eq!(got, w, "A flags {flags:x}: {i:02x} vs {j:02x}");
                    checked += 1;
                }
            }
        }
        assert!(res.next().is_none());
    }
    assert_eq!(checked, 10 * 92 * 92 + 2 * 224 * 224);
}

// provenance: wine-data dlls/kernel32/tests/file.c test_CreateFile td[] (LGPL-2.1-or-later)
/// file.c test_CreateFile (4526-4650), the td[] loop: each disposition and access on a temp file
/// GetTempFileNameA made; a handle without GENERIC_WRITE fails WriteFile with
/// ERROR_ACCESS_DENIED (issue 0612: CREATE_NEW and OPEN_ALWAYS open the host file writable for
/// GENERIC_READ). Rows 22, 23 and 26 (TRUNCATE_EXISTING without GENERIC_WRITE) are todo_wine
/// in Wine 12: left out. SetFileTime's access checks are todo_wine too.
#[test]
fn create_file_access_and_write() {
    in_own_process(
        concat!(module_path!(), "::create_file_access_and_write"),
        || {
            const R: u32 = 0x8000_0000;
            const W: u32 = 0x4000_0000;
            use CreationDisposition::*;
            let disposition = |n: u32| match n {
                1 => Ok(CREATE_NEW),
                2 => Ok(CREATE_ALWAYS),
                3 => Ok(OPEN_EXISTING),
                4 => Ok(OPEN_ALWAYS),
                5 => Ok(TRUNCATE_EXISTING),
                _ => Err(n),
            };
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("createaccess");
            put_a(&mut ctx, 0x2000, b".\\\0");
            put_a(&mut ctx, 0x2100, b"tmp\0");
            assert_ne!(GetTempFileNameA(&mut ctx, 0x2000, 0x2100, 0, 0x2200), 0);
            #[rustfmt::skip]
            let td: &[(u32, u32, u32, bool)] = &[
                (0, 0, 87, false),
                (0, R, 87, false),
                (0, R | W, 87, false),
                (1, 0, 80, true),
                (1, 0, 0, true),
                (1, R, 0, true),
                (1, W, 0, true),
                (1, R | W, 0, false),
                (2, 0, 0, false),
                (2, R, 0, false),
                (2, W, 0, false),
                (2, R | W, 0, true),
                (3, 0, 2, false),
                (2, 0, 0, false),
                (3, 0, 0, false),
                (3, R, 0, false),
                (3, W, 0, false),
                (3, R | W, 0, true),
                (4, 0, 0, false),
                (4, R, 0, false),
                (4, W, 0, false),
                (4, R | W, 0, false),
                (5, W, 0, false),
                (5, R | W, 0, false),
            ];
            for (i, &(disp, access, error, clean_up)) in td.iter().enumerate() {
                set_last_error(0xdeadbeef);
                let h = CreateFileA(
                    &mut ctx,
                    Ptr::new(0x2200),
                    access,
                    0,
                    Ptr::new(0),
                    disposition(disp),
                    0,
                    0,
                );
                if error == 0 {
                    assert!(!h.is_invalid(), "{i}: CreateFile error {}", last_error());
                    put_a(&mut ctx, 0x2800, &[0; 4]);
                    set_last_error(0xdeadbeef);
                    let ret = WriteFile(
                        &mut ctx,
                        h.to_raw(),
                        Ptr::new(0x2800),
                        4,
                        Ptr::new(0x2900),
                        Ptr::new(0),
                    );
                    if access & W != 0 {
                        assert_ne!(ret, 0, "{i}: WriteFile error {}", last_error());
                    } else {
                        assert_eq!(ret, 0, "{i}: WriteFile should fail");
                        assert_eq!(last_error(), 5, "{i}: ERROR_ACCESS_DENIED");
                    }
                    assert!(CloseHandle(&mut ctx, h));
                } else {
                    assert!(h.is_invalid(), "{i}: CreateFile should fail");
                    assert_eq!(last_error(), error, "{i}");
                }
                if clean_up {
                    DeleteFileA(&mut ctx, Ptr::new(0x2200));
                }
            }
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: Wine 12 runs of tools/wineprobe/kernel32_memstatus.c)
/// GlobalMemoryStatus's DWORDs from GlobalMemoryStatusEx's figures, as Wine 12 derived them in
/// the same run (issue 0745: these were hand-evaluated from heap.c before). The runs: the probe
/// as built (version 10: clamped; not LARGE_ADDRESS_AWARE: physical at most MAXLONG; the free
/// physical + free page file DWORD sum wraps below 2 GB: no cut), with LARGE_ADDRESS_AWARE set
/// (the sum wraps to 2 GB or more: the free page file is cut to 0x80000000), and with OS and
/// subsystem version 3.10 (an old binary: page file figures at most MAXLONG).
#[test]
fn global_memory_status_dwords_follow_wine() {
    let dwords = |ex: [u64; 6], laa: bool, old: bool| {
        super::memstatus_wine::memory_status_dwords(ex, true, laa, old)
    };
    assert_eq!(
        dwords(
            [
                0xf9c6dd000,
                0xaa84e3000,
                0x319c6dc000,
                0x2377072000,
                0x7ffe0000,
                0x7f741000
            ],
            false,
            false
        ),
        [
            0x7fffffff, 0x7fffffff, 0xfff7ffff, 0xffffffff, 0x7ffe0000, 0x7f741000
        ]
    );
    assert_eq!(
        dwords(
            [
                0xf9c6dd000,
                0xaa6fe7000,
                0x319c6dc000,
                0x2375b7e000,
                0xfffe0000,
                0xff73b000
            ],
            true,
            false
        ),
        [
            0xffffffff, 0xffffffff, 0xfff7ffff, 0x80000000, 0xfffe0000, 0xff73b000
        ]
    );
    assert_eq!(
        dwords(
            [
                0xf9c6dd000,
                0xaa7f9b000,
                0x319c6dc000,
                0x2376b4c000,
                0x7ffe0000,
                0x7f739000
            ],
            false,
            true
        ),
        [
            0x7fffffff, 0x7fffffff, 0x7fffffff, 0x7fffffff, 0x7ffe0000, 0x7f739000
        ]
    );
}

/// GlobalMemoryStatusEx reports at least the guest's memory as physical memory (issue 457,
/// addccde1): programs size their caches from ullTotalPhys/ullAvailPhys, and a figure below
/// what they can allocate made them over- or under-commit. This is winapi's model, not a Wine
/// value: Wine reports the host's memory, which is always at least the process's.
#[test]
fn global_memory_status_ex_covers_guest_memory() {
    let mut ctx = context();
    ctx.memory.write::<u32>(BUF, 64);
    assert!(GlobalMemoryStatusEx(&mut ctx, BUF));
    let ex = |i: u32| ctx.memory.read::<u64>(BUF + 8 + 8 * i);
    let guest = runtime::guest_size() as u64;
    assert!(
        ex(0) >= guest,
        "ullTotalPhys {} below the guest's {guest}",
        ex(0)
    );
    assert!(ex(1) <= ex(0) && ex(3) <= ex(2));
    assert!(ex(2) >= ex(0), "the commit limit covers physical memory");
}

// provenance: clean (values recorded by running Wine 12: deusex-web
// tools/wineprobe/kernel32_wtrace_0633_0636.c)
/// Issues 0633-0636 (wtrace sequence replays), expected values recorded under Wine 12 by
/// deusex-web tools/wineprobe/kernel32_wtrace_0633_0636.c (.wine.txt):
/// - CreateFileA's success clears the last error, ERROR_ALREADY_EXISTS for OPEN_ALWAYS and
///   CREATE_ALWAYS on an existing file;
/// - FindFirstFileA reports a regular file as FILE_ATTRIBUTE_ARCHIVE and leaves the caller's
///   bytes after cFileName's and cAlternateFileName's terminators;
/// - RegOpenKeyExA with no access (or only KEY_WOW64_* bits) is ERROR_ACCESS_DENIED with a
///   NULL key; a root with no subkey is the root itself;
/// - RegQueryValueExA of a missing value sets *type REG_NONE (and *count 0 without data);
///   data without a count is ERROR_INVALID_PARAMETER.
#[test]
fn wtrace_0633_0636() {
    in_own_process(concat!(module_path!(), "::wtrace_0633_0636"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let dir = own_dir("wtrace0633");
        put_a(&mut ctx, 0x2000, b"a.txt\0");
        let create = |ctx: &mut runtime::Context, access: u32, disp: CreationDisposition| {
            set_last_error(0xdeadbeef);
            let h = CreateFileA(
                ctx,
                Ptr::new(0x2000),
                access,
                0,
                Ptr::new(0),
                Ok(disp),
                0,
                0,
            );
            assert!(!h.is_invalid());
            let err = last_error();
            assert!(CloseHandle(ctx, h));
            err
        };
        use CreationDisposition::*;
        assert_eq!(create(&mut ctx, 0x4000_0000, CREATE_NEW), 0);
        assert_eq!(create(&mut ctx, 0x8000_0000, OPEN_EXISTING), 0);
        assert_eq!(create(&mut ctx, 0x4000_0000, TRUNCATE_EXISTING), 0);
        assert_eq!(create(&mut ctx, 0x4000_0000, OPEN_ALWAYS), 183);
        assert_eq!(create(&mut ctx, 0x4000_0000, CREATE_ALWAYS), 183);

        put_a(&mut ctx, 0x2100, b"*.txt\0");
        let fd = 0x3000u32;
        put_a(&mut ctx, fd, &[0xcc; 320]);
        let h = FindFirstFileA(&mut ctx, Ptr::new(0x2100), Ptr::new(fd));
        assert!(!h.is_invalid());
        assert_eq!(ctx.memory.read::<u32>(fd), 0x20); // FILE_ATTRIBUTE_ARCHIVE
        let name = get_a(&ctx, fd + 44, 260);
        assert_eq!(&name[..6], b"a.txt\0");
        assert!(
            name[6..].iter().all(|&b| b == 0xcc),
            "bytes after the NUL kept"
        );
        assert_eq!(get_a(&ctx, fd + 44 + 260, 2), [0, 0xcc]);
        std::fs::remove_dir_all(&dir).unwrap();

        use crate::advapi32::{RegCreateKeyA, RegOpenKeyExA, RegQueryValueExA, RegSetValueExA};
        // An existing key (the probe's own; the registry file is empty here).
        put_a(&mut ctx, 0x2200, b"Software\\k32covprobe\0");
        assert_eq!(RegCreateKeyA(&mut ctx, 0x8000_0001, 0x2200, 0x2300), 0);
        let made = ctx.memory.read::<u32>(0x2300);
        put_a(&mut ctx, 0x2280, b"v\0x\0");
        assert_eq!(RegSetValueExA(&mut ctx, made, 0x2280, 0, 1, 0x2282, 2), 0);
        for sam in [0u32, 0x200, 0x100] {
            ctx.memory.write::<u32>(0x2300, 0xdeadbeef);
            assert_eq!(
                RegOpenKeyExA(&mut ctx, 0x8000_0001, 0x2200, 0, sam, 0x2300),
                5,
                "{sam:#x}"
            );
            assert_eq!(ctx.memory.read::<u32>(0x2300), 0, "{sam:#x}: NULL key");
        }
        put_a(&mut ctx, 0x2400, b"\0");
        for sub in [0x2400u32, 0] {
            ctx.memory.write::<u32>(0x2300, 0xdeadbeef);
            assert_eq!(RegOpenKeyExA(&mut ctx, 0x8000_0001, sub, 0, 0, 0x2300), 0);
            assert_eq!(
                ctx.memory.read::<u32>(0x2300),
                0x8000_0001,
                "the root itself"
            );
        }
        // A missing value under an open key (HKCU itself: the registry file is empty here).
        put_a(&mut ctx, 0x2500, b"NoSuchValue\0");
        ctx.memory.write::<u32>(0x2600, 0xdeadbeef);
        ctx.memory.write::<u32>(0x2604, 77);
        assert_eq!(
            RegQueryValueExA(&mut ctx, 0x8000_0001, 0x2500, 0, 0x2600, 0, 0x2604),
            2
        );
        assert_eq!(ctx.memory.read::<u32>(0x2600), 0, "REG_NONE");
        assert_eq!(ctx.memory.read::<u32>(0x2604), 0);
        ctx.memory.write::<u32>(0x2600, 0xdeadbeef);
        ctx.memory.write::<u32>(0x2604, 77);
        assert_eq!(
            RegQueryValueExA(&mut ctx, 0x8000_0001, 0x2500, 0, 0x2600, 0x2700, 0x2604),
            2
        );
        assert_eq!(ctx.memory.read::<u32>(0x2600), 0, "REG_NONE");
        assert_eq!(ctx.memory.read::<u32>(0x2604), 77);
        assert_eq!(
            RegQueryValueExA(&mut ctx, 0x8000_0001, 0x2500, 0, 0x2600, 0x2700, 0),
            87
        );
    });
}

// ---- push25: functions winapi lacked or stubbed, against Wine 12
// (tools/wineprobe/kernel32_push_missing.c, recorded under wine-12.0-rc1)

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// Serial ports and console input on a file, NULL and INVALID_HANDLE_VALUE: Wine 12 fails
/// every Comm call with ERROR_INVALID_HANDLE, except a NULL DCB or timeouts pointer and an
/// EscapeCommFunction function out of 1..=9 (ERROR_INVALID_PARAMETER first) and
/// SetCommTimeouts on a file (ERROR_NOT_SUPPORTED); the console input calls are
/// ERROR_INVALID_HANDLE with the count 0 (Peek/Read) or untouched.
#[test]
fn push_comm_and_console_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_comm_and_console_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushcomm");
            put_a(&mut ctx, 0x2000, b"push_missing.tmp\0");
            let file = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!file.is_invalid());
            let (dcb, buf, count) = (0x3000u32, 0x3100u32, 0x3200u32);
            let r = |ctx: &mut runtime::Context, f: &dyn Fn(&mut runtime::Context) -> bool| {
                set_last_error(0xdeadbeef);
                let ok = f(ctx);
                (ok, last_error())
            };
            for (h, name) in [(file.to_raw(), "file"), (0, "NULL"), (u32::MAX, "INVALID")] {
                let timeouts_error = if name == "file" { 50 } else { 6 };
                assert_eq!(
                    r(&mut ctx, &|c| GetCommState(c, h, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| GetCommState(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommState(c, h, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommState(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| SetCommTimeouts(c, h, dcb)),
                    (false, timeouts_error),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| ClearCommError(c, h, buf, dcb)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 5)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 0)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| EscapeCommFunction(c, h, 10)),
                    (false, 87),
                    "{name}"
                );
                assert_eq!(
                    r(&mut ctx, &|c| GetCommModemStatus(c, h, buf)),
                    (false, 6),
                    "{name}"
                );
                assert_eq!(r(&mut ctx, &|c| PurgeComm(c, h, 0xc)), (false, 6), "{name}");
                assert_eq!(
                    r(&mut ctx, &|c| SetupComm(c, h, 1024, 1024)),
                    (false, 6),
                    "{name}"
                );
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| GetNumberOfConsoleInputEvents(c, h, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 77);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| PeekConsoleInputA(c, h, buf, 2, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| ReadConsoleA(c, h, buf, 64, count, 0)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(
                    r(&mut ctx, &|c| ReadConsoleInputA(c, h, buf, 2, count)),
                    (false, 6)
                );
                assert_eq!(ctx.memory.read::<u32>(count), 0);
                ctx.memory.write::<u32>(count, 77);
                assert_eq!(r(&mut ctx, &|c| GetConsoleMode(c, h, count)), (false, 6));
                assert_eq!(ctx.memory.read::<u32>(count), 77);
                assert_eq!(r(&mut ctx, &|c| SetConsoleMode(c, h, 1)), (false, 6));
            }
            // Beep: TRUE, with Wine's console ioctl error left behind.
            assert_eq!(r(&mut ctx, &|c| Beep(c, 440, 1)), (true, 12));
            assert!(CloseHandle(&mut ctx, file));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// OVERLAPPED I/O on a synchronous handle (Wine 12): the write and read happen at Offset, the
/// file pointer ends after them, Internal/InternalHigh are the status and count, and the
/// event is signaled; reading past the end is FALSE with ERROR_HANDLE_EOF, Internal
/// STATUS_END_OF_FILE, *count 0, the event still signaled, where a plain read is TRUE with 0.
/// GetOverlappedResult reports Internal: 0 -> TRUE with InternalHigh, STATUS_END_OF_FILE ->
/// ERROR_HANDLE_EOF, STATUS_PENDING without waiting -> ERROR_IO_INCOMPLETE (count untouched).
#[test]
fn push_overlapped_io_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_overlapped_io_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushov");
            put_a(&mut ctx, 0x2000, b"push_ov.tmp\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let (ov, n, data, rd) = (0x3000u32, 0x3100u32, 0x3200u32, 0x3300u32);
            put_a(&mut ctx, data, b"abcdef");
            let set_ov = |ctx: &mut runtime::Context, offset: u32| {
                for i in 0..5 {
                    ctx.memory.write::<u32>(ov + 4 * i, 0);
                }
                ctx.memory.write::<u32>(ov + 8, offset);
                ctx.memory.write::<u32>(ov + 16, ev.to_raw());
            };
            let signaled = |ctx: &mut runtime::Context| {
                let s = WaitForSingleObject(ctx, ev, 0) == 0;
                ResetEvent(ctx, ev);
                s
            };
            set_ov(&mut ctx, 4);
            ctx.memory.write::<u32>(n, 77);
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(data),
                    6,
                    Ptr::new(n),
                    Ptr::new(ov)
                ),
                1
            );
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (6, 0, 6)
            );
            assert!(signaled(&mut ctx));
            assert_eq!(GetFileSize(&mut ctx, f, Ptr::new(0)), 10);

            set_ov(&mut ctx, 6);
            ctx.memory.write::<u32>(n, 77);
            assert!(ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(ov)
            ));
            assert_eq!(get_a(&ctx, rd, 3), b"cde");
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (3, 0, 3)
            );
            assert!(signaled(&mut ctx));
            assert_eq!(
                SetFilePointer(&mut ctx, f, 0, Ptr::new(0), Ok(MoveMethod::FILE_CURRENT)),
                9
            );

            set_ov(&mut ctx, 100);
            ctx.memory.write::<u32>(n, 77);
            set_last_error(0xdeadbeef);
            assert!(!ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(ov)
            ));
            assert_eq!(last_error(), 38);
            assert_eq!(
                (
                    ctx.memory.read::<u32>(n),
                    ctx.memory.read::<u32>(ov),
                    ctx.memory.read::<u32>(ov + 4)
                ),
                (0, 0xc000_0011, 0)
            );
            assert!(signaled(&mut ctx));
            SetFilePointer(&mut ctx, f, 100, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
            ctx.memory.write::<u32>(n, 77);
            assert!(ReadFile(
                &mut ctx,
                f,
                Ptr::new(rd),
                3,
                Ptr::new(n),
                Ptr::new(0)
            ));
            assert_eq!(ctx.memory.read::<u32>(n), 0);

            let result = |ctx: &mut runtime::Context, internal: u32, high: u32| {
                ctx.memory.write::<u32>(ov, internal);
                ctx.memory.write::<u32>(ov + 4, high);
                ctx.memory.write::<u32>(n, 77);
                set_last_error(0xdeadbeef);
                let ok = GetOverlappedResult(ctx, f.to_raw(), ov, n, false);
                (ok, last_error(), ctx.memory.read::<u32>(n))
            };
            assert_eq!(result(&mut ctx, 0, 1234), (true, 0, 1234));
            assert_eq!(result(&mut ctx, 0xc000_0011, 5), (false, 38, 5));
            assert_eq!(result(&mut ctx, 0x103, 5), (false, 996, 77));
            assert!(CloseHandle(&mut ctx, f));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: Wine 12 runs of tools/wineprobe/advapi32_regopen.c, as NT and as win98)
/// Issues 0742/0743: RegOpenKeyA opens a subkey (MAXIMUM_ALLOWED, not access 0); its NULL key
/// pointer is ERROR_INVALID_PARAMETER and an empty or NULL name the handle itself, bad or not.
/// RegOpenKeyExA looks the key up before checking the access: a bad handle is
/// ERROR_INVALID_HANDLE and a missing key ERROR_FILE_NOT_FOUND with access 0 too; an existing
/// key (or an open key with an empty name) with access 0 is ERROR_ACCESS_DENIED; *key is NULL on
/// every failure. On a Win9x version profile the access mask is ignored (recorded with Wine 12
/// set to win98), so access 0 opens.
#[test]
fn regopen_follows_wine() {
    in_own_process(concat!(module_path!(), "::regopen_follows_wine"), || {
        use crate::advapi32::{RegCreateKeyA, RegOpenKeyA, RegOpenKeyExA, RegSetValueExA};
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        const HKCU: u32 = 0x8000_0001;
        let (key, made_at) = (0x2300u32, 0x2310u32);
        put_a(&mut ctx, 0x2000, b"Software\\k32covprobe\0");
        put_a(&mut ctx, 0x2040, b"Software\\k32covprobe_missing\0");
        put_a(&mut ctx, 0x2080, b"Software\0");
        put_a(&mut ctx, 0x20c0, b"\0");
        put_a(&mut ctx, 0x20d0, b"v\0x\0");
        assert_eq!(RegCreateKeyA(&mut ctx, HKCU, 0x2000, made_at), 0);
        let made = ctx.memory.read::<u32>(made_at);
        assert_eq!(RegSetValueExA(&mut ctx, made, 0x20d0, 0, 1, 0x20d2, 2), 0);

        let open_a = |ctx: &mut runtime::Context, root: u32, name: u32| {
            ctx.memory.write::<u32>(key, 0xdeadbeef);
            let r = RegOpenKeyA(ctx, root, name, key);
            (r, ctx.memory.read::<u32>(key))
        };
        let (r, k) = open_a(&mut ctx, HKCU, 0x2000);
        assert_eq!(r, 0);
        assert!(k != 0 && k != 0xdeadbeef);
        assert_eq!(open_a(&mut ctx, HKCU, 0x2040), (2, 0));
        assert_eq!(RegOpenKeyA(&mut ctx, HKCU, 0x2000, 0), 87);
        assert_eq!(open_a(&mut ctx, HKCU, 0x20c0), (0, HKCU));
        assert_eq!(open_a(&mut ctx, 0x1234, 0), (0, 0x1234));
        assert_eq!(open_a(&mut ctx, 0x1234, 0x2080).0, 6);

        let open_ex = |ctx: &mut runtime::Context, root: u32, name: u32, sam: u32| {
            ctx.memory.write::<u32>(key, 0xdeadbeef);
            let r = RegOpenKeyExA(ctx, root, name, 0, sam, key);
            let k = ctx.memory.read::<u32>(key);
            (
                r,
                if k == 0 {
                    "NULL"
                } else if k == 0xdeadbeef {
                    "untouched"
                } else {
                    "set"
                },
            )
        };
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2000, 0), (5, "NULL"));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2000, 0x20019), (0, "set"));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2000, 0x0200_0000), (0, "set"));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2040, 0), (2, "NULL"));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2040, 0x20019), (2, "NULL"));
        assert_eq!(open_ex(&mut ctx, 0x1234, 0x2080, 0), (6, "NULL"));
        assert_eq!(open_ex(&mut ctx, 0x1234, 0x2080, 0x20019), (6, "NULL"));
        assert_eq!(open_ex(&mut ctx, made, 0x20c0, 0), (5, "NULL"));
        assert_eq!(open_ex(&mut ctx, made, 0x20c0, 0x20019), (0, "set"));

        // Win9x (the probe's second run, Wine 12 with Version=win98): the access mask is
        // ignored, so access 0 opens; the rest is as on NT.
        let v = crate::kernel32::osversion::by_name("win98").expect("win98 profile");
        crate::kernel32::osversion::set_for_test(Some(v));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2000, 0), (0, "set"));
        assert_eq!(open_ex(&mut ctx, made, 0x20c0, 0), (0, "set"));
        assert_eq!(open_ex(&mut ctx, HKCU, 0x2040, 0), (2, "NULL"));
        assert_eq!(open_ex(&mut ctx, 0x1234, 0x2080, 0), (6, "NULL"));
        crate::kernel32::osversion::set_for_test(None);
    });
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_access.c)
/// Issue 0745: what each CreateFile access mask lets through (Wine 12): GENERIC_ALL reads and
/// writes; GENERIC_READ and FILE_READ_DATA read; GENERIC_WRITE, FILE_WRITE_DATA and
/// FILE_APPEND_DATA write; the rest is ERROR_ACCESS_DENIED, except that MAXIMUM_ALLOWED reads and
/// its write is ERROR_INVALID_HANDLE. ReadFileEx checks as ReadFile does.
#[test]
fn file_access_masks_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::file_access_masks_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("access");
            std::fs::write(dir.join("access.tmp"), b"abcd").unwrap();
            put_a(&mut ctx, 0x2000, b"access.tmp\0");
            put_a(&mut ctx, 0x2100, b"x");
            let (n, buf, ov) = (0x2200u32, 0x2300u32, 0x2400u32);
            // (access, write error, read error); 0 = succeeds.
            let cases: &[(u32, u32, u32)] = &[
                (0x1000_0000, 0, 0), // GENERIC_ALL
                (0x0200_0000, 6, 0), // MAXIMUM_ALLOWED
                (0x2, 0, 5),         // FILE_WRITE_DATA
                (0x4, 0, 5),         // FILE_APPEND_DATA
                (0x1, 5, 0),         // FILE_READ_DATA
                (0x4000_0000, 0, 5), // GENERIC_WRITE
                (0x8000_0000, 5, 0), // GENERIC_READ
            ];
            for &(access, werr, rerr) in cases {
                let h = CreateFileA(
                    &mut ctx,
                    Ptr::new(0x2000),
                    access,
                    3,
                    Ptr::new(0),
                    Ok(CreationDisposition::OPEN_EXISTING),
                    0,
                    0,
                );
                assert!(!h.is_invalid(), "{access:#x}");
                set_last_error(0xdeadbeef);
                let w = WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(0x2100),
                    1,
                    Ptr::new(n),
                    Ptr::new(0),
                );
                assert_eq!(
                    (w != 0, if w != 0 { 0 } else { last_error() }),
                    (werr == 0, werr),
                    "write {access:#x}"
                );
                SetFilePointer(&mut ctx, h, 0, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
                set_last_error(0xdeadbeef);
                let r = ReadFile(&mut ctx, h, Ptr::new(buf), 1, Ptr::new(n), Ptr::new(0));
                assert_eq!(
                    (r, if r { 0 } else { last_error() }),
                    (rerr == 0, rerr),
                    "read {access:#x}"
                );
                for i in 0..5 {
                    ctx.memory.write::<u32>(ov + 4 * i, 0);
                }
                set_last_error(0xdeadbeef);
                let rx = ReadFileEx(&mut ctx, h, buf, 1, ov, 0);
                assert_eq!(
                    (rx, if rx { 0 } else { last_error() }),
                    (rerr == 0, rerr),
                    "readex {access:#x}"
                );
                assert!(CloseHandle(&mut ctx, h));
            }
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// _lcreat/_lwrite/_llseek/_hwrite/_lread/_hread/_lclose/_lopen, SearchPathA and OpenFile
/// as Wine 12 runs them.
#[test]
fn push_lfile_searchpath_openfile_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_lfile_searchpath_openfile_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushlfile");
            let (name, text, rd) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, name, b"push_l.tmp\0");
            put_a(&mut ctx, text, b"hello world");
            let hf = _lcreat(&mut ctx, name, 0);
            assert_ne!(hf, u32::MAX);
            assert_eq!(_lwrite(&mut ctx, hf, text, 11), 11);
            assert_eq!(_llseek(&mut ctx, hf, 0, 2), 11);
            assert_eq!(_llseek(&mut ctx, hf, 6, 0), 6);
            assert_eq!(_hwrite(&mut ctx, hf, text, 0), 0);
            assert_eq!(
                GetFileSize(&mut ctx, crate::HANDLE::from_raw(hf), Ptr::new(0)),
                6
            );
            assert_eq!(_llseek(&mut ctx, hf, 0, 0), 0);
            put_a(&mut ctx, rd, &[0; 16]);
            assert_eq!(_lread(&mut ctx, hf, rd, 16), 6);
            assert_eq!(get_a(&ctx, rd, 7), b"hello \0");
            assert_eq!(_hread(&mut ctx, hf, rd, 16), 0);
            set_last_error(0xdeadbeef);
            assert_eq!(_llseek(&mut ctx, hf, -1, 0), u32::MAX);
            assert_eq!(last_error(), 131);
            assert_eq!(_llseek(&mut ctx, hf, 0, 3), u32::MAX);
            assert_eq!(last_error(), 87);
            assert_eq!(_lclose(&mut ctx, hf), 0);
            let hf2 = _lopen(&mut ctx, name, 0); // OF_READ
            assert_ne!(hf2, u32::MAX);
            set_last_error(0xdeadbeef);
            assert_eq!(_lwrite(&mut ctx, hf2, text, 2), u32::MAX);
            assert_eq!(last_error(), 5);
            _lclose(&mut ctx, hf2);
            put_a(&mut ctx, 0x2300, b"no_such_l.tmp\0");
            set_last_error(0xdeadbeef);
            assert_eq!(_lopen(&mut ctx, 0x2300, 0), u32::MAX);
            assert_eq!(last_error(), 2);

            // SearchPathA: a buffer too small gives the size needed (with the NUL); the part is the
            // name; an extension is added only to a name without one; a path "." searches the
            // current directory, as ".\name" does; a missing file is ERROR_FILE_NOT_FOUND, a blank
            // name ERROR_INVALID_PARAMETER.
            let (full, part) = (0x4000u32, 0x2400u32);
            let search = |ctx: &mut runtime::Context, path: u32, name: u32, ext: u32, size: u32| {
                set_last_error(0xdeadbeef);
                let n = SearchPathA(ctx, path, name, ext, size, full, part);
                (n, last_error())
            };
            let (n, _) = search(&mut ctx, 0, name, 0, 0x200);
            assert!(n > 0);
            let found = String::from_utf8(get_a(&ctx, full, n as usize)).unwrap();
            assert!(found.ends_with("\\push_l.tmp"), "{found}");
            assert_eq!(ctx.memory.read::<u8>(full + n), 0);
            assert_eq!(
                get_a(&ctx, ctx.memory.read::<u32>(part), 11),
                b"push_l.tmp\0"
            );
            assert_eq!(search(&mut ctx, 0, name, 0, 16), (n + 1, 0xdeadbeef));
            put_a(&mut ctx, 0x2500, b"push_l\0");
            put_a(&mut ctx, 0x2510, b".tmp\0");
            put_a(&mut ctx, 0x2520, b".xyz\0");
            put_a(&mut ctx, 0x2530, b".\0");
            put_a(&mut ctx, 0x2540, b".\\push_l.tmp\0");
            put_a(&mut ctx, 0x2560, b"no_such_search.tmp\0");
            put_a(&mut ctx, 0x2580, b"  \0");
            assert!(search(&mut ctx, 0, 0x2500, 0x2510, 0x200).0 > 0);
            assert!(search(&mut ctx, 0, name, 0x2520, 0x200).0 > 0);
            assert!(search(&mut ctx, 0x2530, name, 0, 0x200).0 > 0);
            assert!(search(&mut ctx, 0, 0x2540, 0, 0x200).0 > 0);
            assert_eq!(search(&mut ctx, 0, 0x2560, 0, 0x200), (0, 2));
            assert_eq!(search(&mut ctx, 0, 0x2580, 0, 0x200), (0, 87));

            // OpenFile: OF_EXIST is TRUE with cBytes 136, nErrCode 0 and the full path; OF_PARSE
            // returns 0 with fFixedDisk 1; a missing file is HFILE_ERROR with nErrCode 2; OF_READ
            // opens; OF_DELETE deletes and returns TRUE.
            let ofs = 0x5000u32;
            put_a(&mut ctx, ofs, &[0; 136]);
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x4000), 1);
            assert_eq!(
                (ctx.memory.read::<u8>(ofs), ctx.memory.read::<u16>(ofs + 2)),
                (136, 0)
            );
            assert!(ctx.memory.read_str(ofs + 8).ends_with("\\push_l.tmp"));
            put_a(&mut ctx, ofs, &[0; 136]);
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x100), 0);
            assert_eq!(ctx.memory.read::<u8>(ofs + 1), 1);
            assert!(ctx.memory.read_str(ofs + 8).ends_with("\\push_l.tmp"));
            put_a(&mut ctx, ofs, &[0; 136]);
            set_last_error(0xdeadbeef);
            assert_eq!(OpenFile(&mut ctx, 0x2300, ofs, 0), u32::MAX);
            assert_eq!((last_error(), ctx.memory.read::<u16>(ofs + 2)), (2, 2));
            let h = OpenFile(&mut ctx, name, ofs, 0);
            assert_ne!(h, u32::MAX);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert_eq!(OpenFile(&mut ctx, name, ofs, 0x200), 1);
            assert!(!dir.join("push_l.tmp").exists());
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// provenance: clean (expected values: a Wine 12 run of tools/wineprobe/kernel32_push_missing.c)
/// LoadModule, GetProfileStringA, SetLocalTime, UTRegister/UTUnRegister, OpenProcess,
/// SetThreadPriority/GetThreadPriority and GetThreadContext as Wine 12 runs them.
#[test]
fn push_misc_follow_wine() {
    in_own_process(concat!(module_path!(), "::push_misc_follow_wine"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let _dir = own_dir("pushmisc");
        put_a(&mut ctx, 0x2000, b"no_such_program_xyz.exe\0");
        assert_eq!(LoadModule(&mut ctx, 0x2000, 0), 2);
        assert_eq!(LoadModule(&mut ctx, 0, 0), 2);

        put_a(&mut ctx, 0x2100, b"NoSuchSectionXyz\0");
        put_a(&mut ctx, 0x2120, b"NoKey\0");
        put_a(&mut ctx, 0x2130, b"dflt\0");
        put_a(&mut ctx, 0x2200, &[b'x'; 64]);
        assert_eq!(
            GetProfileStringA(&mut ctx, 0x2100, 0x2120, 0x2130, 0x2200, 64),
            4
        );
        assert_eq!(get_a(&ctx, 0x2200, 5), b"dflt\0");
        put_a(&mut ctx, 0x2200, &[b'x'; 64]);
        assert_eq!(
            GetProfileStringA(&mut ctx, 0x2100, 0x2120, 0x2130, 0x2200, 3),
            2
        );
        assert_eq!(get_a(&ctx, 0x2200, 3), b"df\0");

        let st = 0x2300u32;
        GetLocalTime(&mut ctx, Ptr::new(st));
        set_last_error(0xdeadbeef);
        assert!(SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 0xdeadbeef);
        let year = ctx.memory.read::<u16>(st);
        ctx.memory.write::<u16>(st, year + 1);
        assert!(!SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 1314);
        ctx.memory.write::<u16>(st + 2, 13);
        assert!(!SetLocalTime(&mut ctx, st));
        assert_eq!(last_error(), 87);

        put_a(&mut ctx, 0x2400, b"nosuch16.dll\0");
        put_a(&mut ctx, 0x2420, b"UTProc\0");
        ctx.memory.write::<u32>(0x2440, 0x1234);
        set_last_error(0xdeadbeef);
        assert!(!UTRegister(
            &mut ctx, 0x40_0000, 0x2400, 0, 0x2420, 0x2440, 0, 0
        ));
        assert_eq!((last_error(), ctx.memory.read::<u32>(0x2440)), (2, 0x1234));
        UTUnRegister(&mut ctx, 0x40_0000);

        let pid = GetCurrentProcessId(&mut ctx);
        set_last_error(0xdeadbeef);
        assert_ne!(OpenProcess(&mut ctx, 0x400, false, pid), 0);
        assert_eq!(last_error(), 0xdeadbeef);
        assert_eq!(OpenProcess(&mut ctx, 0x400, false, 0xffff_fff0), 0);
        assert_eq!(last_error(), 87);
        assert_eq!(OpenProcess(&mut ctx, 0x400, false, 0), 0);
        assert_eq!(last_error(), 87);

        let me = GetCurrentThread(&mut ctx);
        let set = |ctx: &mut runtime::Context, h: crate::HANDLE, p: i32| {
            set_last_error(0xdeadbeef);
            (SetThreadPriority(ctx, h, p as u32), last_error())
        };
        assert_eq!(set(&mut ctx, me, 1), (true, 0xdeadbeef));
        assert_eq!(GetThreadPriority(&mut ctx, me), 1);
        assert_eq!(set(&mut ctx, me, 15), (true, 0xdeadbeef));
        assert_eq!(GetThreadPriority(&mut ctx, me), 15);
        assert_eq!(set(&mut ctx, me, 7), (false, 87));
        assert_eq!(set(&mut ctx, me, 0), (true, 0xdeadbeef));
        assert_eq!(set(&mut ctx, crate::HANDLE::from_raw(0), 0), (false, 6));

        set_last_error(0xdeadbeef);
        assert!(!GetThreadContext(&mut ctx, 0, 0x2500));
        assert_eq!(last_error(), 6);
    });
}

// ---- change.c test_FindFirstChangeNotification (100-142, 153-249) and test_ffcn (253-358)

// provenance: wine-data dlls/kernel32/tests/change.c test_FindFirstChangeNotification, test_ffcn (LGPL-2.1-or-later)
#[test]
fn push_change_notifications_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_change_notifications_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushchange");
            const NOT_SIGNALED: u32 = 0x102; // WAIT_TIMEOUT
            let h = crate::HANDLE::from_raw;
            // 100-103 a missing path: ERROR_FILE_NOT_FOUND
            put_a(&mut ctx, 0x2000, b"not-a-file\0");
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0x2000, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 2);
            // 105-109 NULL: ERROR_PATH_NOT_FOUND
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 3);
            // 111-117 NULL handles: ERROR_INVALID_HANDLE
            assert!(!FindNextChangeNotification(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(!FindCloseChangeNotification(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);

            put_a(&mut ctx, 0x2100, b"work\0");
            put_a(&mut ctx, 0x2200, b"work\\FCN1.tmp\0");
            put_a(&mut ctx, 0x2300, b"work\\FCN1.tmpdir\0");
            put_a(&mut ctx, 0x2400, b"work\\FCN1.tmpdirnew\0");
            put_a(&mut ctx, 0x2500, b"work\\FCN1.tmpnew\0");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2100), 0));
            let create = |ctx: &mut runtime::Context, name: u32, access: u32| {
                CreateFileA(
                    ctx,
                    Ptr::new(name),
                    access,
                    0,
                    Ptr::new(0),
                    Ok(CreationDisposition::CREATE_ALWAYS),
                    0x80,
                    0,
                )
            };
            let f = create(&mut ctx, 0x2200, 0xc000_0000);
            assert!(!f.is_invalid());
            assert!(CloseHandle(&mut ctx, f));
            // 138-142 a file: ERROR_DIRECTORY
            assert_eq!(
                FindFirstChangeNotificationA(&mut ctx, 0x2200, false, 1),
                u32::MAX
            );
            assert_eq!(last_error(), 267);

            // A watch's state after `change`: (signaled, then FindClose succeeded).
            let watch = |ctx: &mut runtime::Context,
                         path: u32,
                         filter: u32,
                         change: &mut dyn FnMut(&mut runtime::Context)| {
                let n = FindFirstChangeNotificationA(ctx, path, false, filter);
                assert_ne!(n, u32::MAX, "error {}", last_error());
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), NOT_SIGNALED);
                change(ctx);
                let signaled = WaitForSingleObject(ctx, h(n), 0) == 0;
                assert!(FindCloseChangeNotification(ctx, n));
                signaled
            };
            // 153-157 moving the watched directory itself: no notification
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2300), 0));
            assert!(!watch(&mut ctx, 0x2300, 2, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2300),
                Ptr::new(0x2400)
            ))));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2400)));
            // 168-172 create, 174-178 rename, 180-184 delete a directory
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(
                CreateDirectoryA(ctx, Ptr::new(0x2300), 0)
            )));
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2300),
                Ptr::new(0x2400)
            ))));
            assert!(watch(&mut ctx, 0x2100, 2, &mut |ctx| assert!(
                RemoveDirectoryA(ctx, Ptr::new(0x2400))
            )));
            // A directory filter doesn't see file changes.
            assert!(!watch(&mut ctx, 0x2100, 2, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert!(CloseHandle(ctx, f));
                assert!(DeleteFileA(ctx, Ptr::new(0x2500)));
            }));
            // 189-193 rename, 195-199 delete, 201-208 create a file
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| assert!(MoveFileA(
                ctx,
                Ptr::new(0x2200),
                Ptr::new(0x2500)
            ))));
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| assert!(DeleteFileA(
                ctx,
                Ptr::new(0x2500)
            ))));
            assert!(watch(&mut ctx, 0x2100, 1, &mut |ctx| {
                let f = create(ctx, 0x2500, 0xc000_0000);
                assert!(!f.is_invalid());
                assert!(CloseHandle(ctx, f));
            }));
            // 214-218 attributes
            assert!(watch(&mut ctx, 0x2100, 4, &mut |ctx| assert!(
                SetFileAttributesA(ctx, Ptr::new(0x2500), 0)
            )));
            // 220-230 last write, by writing 2048 bytes
            put_a(&mut ctx, 0x4000, &[0; 2048]);
            assert!(watch(&mut ctx, 0x2100, 0x10, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert_ne!(
                    WriteFile(
                        ctx,
                        f.to_raw(),
                        Ptr::new(0x4000),
                        2048,
                        Ptr::new(0x3800),
                        Ptr::new(0)
                    ),
                    0
                );
                assert!(CloseHandle(ctx, f));
            }));
            // 232-241 size, by truncating and writing half
            assert!(watch(&mut ctx, 0x2100, 8, &mut |ctx| {
                let f = create(ctx, 0x2500, 0x4000_0000);
                assert_ne!(
                    WriteFile(
                        ctx,
                        f.to_raw(),
                        Ptr::new(0x4000),
                        1024,
                        Ptr::new(0x3800),
                        Ptr::new(0)
                    ),
                    0
                );
                assert!(CloseHandle(ctx, f));
            }));
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2500)));

            // test_ffcn 281-353: a subtree watch of file and directory names; FindNext waits
            // for the next change.
            put_a(&mut ctx, 0x2600, b"work\\zoo\0");
            put_a(&mut ctx, 0x2700, b"work\\hoo\0");
            let n = FindFirstChangeNotificationA(&mut ctx, 0x2100, true, 3);
            assert_ne!(n, u32::MAX);
            assert_eq!(WaitForSingleObject(&mut ctx, h(n), 0), NOT_SIGNALED);
            let f = create(&mut ctx, 0x2600, 0xc000_0000);
            assert!(CloseHandle(&mut ctx, f));
            let step = |ctx: &mut runtime::Context| {
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), 0);
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), 0);
                assert!(FindNextChangeNotification(ctx, n));
                assert_eq!(WaitForSingleObject(ctx, h(n), 0), NOT_SIGNALED);
            };
            step(&mut ctx);
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2600)));
            step(&mut ctx);
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2700), 0));
            step(&mut ctx);
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2700)));
            assert_eq!(WaitForSingleObject(&mut ctx, h(n), 0), 0);
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert!(FindNextChangeNotification(&mut ctx, n));
            assert!(FindCloseChangeNotification(&mut ctx, n));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2100)));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- heap.c test_HeapCreate (204-225): GetProcessHeaps

// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (LGPL-2.1-or-later)
#[test]
fn push_get_process_heaps_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_get_process_heaps_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let count = GetProcessHeaps(&mut ctx, 0, 0);
            assert!(count >= 1 && count <= 6);
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            assert_eq!(heap & 0xffff, 0, "wrong heap alignment");
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 1);
            let heap1 = HeapCreate(&mut ctx, 0, 0, 0);
            assert_eq!(heap1 & 0xffff, 0, "wrong heap alignment");
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 2);
            assert_eq!(GetProcessHeaps(&mut ctx, 64, 0x2000), count + 2);
            assert_eq!(ctx.memory.read::<u32>(0x2000), GetProcessHeap(&mut ctx));
            assert_eq!(ctx.memory.read::<u32>(0x2000 + 4 * count), heap);
            // A list too small isn't written.
            ctx.memory.write::<u32>(0x3000, 0x1234);
            assert_eq!(GetProcessHeaps(&mut ctx, 1, 0x3000), count + 2);
            assert_eq!(ctx.memory.read::<u32>(0x3000), 0x1234);
            assert!(HeapDestroy(&mut ctx, heap1));
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count + 1);
            assert!(HeapDestroy(&mut ctx, heap));
            assert_eq!(GetProcessHeaps(&mut ctx, 0, 0), count);
        },
    );
}

// ---- path.c test_GetLongPathNameA (1149-1188) and kernelbase GetLongPathNameW's errors

// provenance: wine-data dlls/kernel32/tests/path.c test_GetLongPathNameA (LGPL-2.1-or-later)
#[test]
fn push_long_path_name_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_long_path_name_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushlongpath");
            // 1149-1153 a wildcard: ERROR_INVALID_NAME
            put_a(&mut ctx, 0x2000, b"sub\\*\0");
            set_last_error(0xdeadbeef);
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 123);
            // NULL: ERROR_INVALID_PARAMETER; empty: ERROR_PATH_NOT_FOUND (GetLongPathNameW)
            assert_eq!(GetLongPathNameA(&mut ctx, 0, 0x3000, 260), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            put_a(&mut ctx, 0x2000, b"\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 3);
            // A missing component: ERROR_FILE_NOT_FOUND
            put_a(&mut ctx, 0x2000, b"nosuchdir\\longfilename.longext\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 0);
            assert_eq!(last_error(), 2);

            std::fs::create_dir(dir.join("Sub")).unwrap();
            std::fs::write(dir.join("Sub").join("longfilename.longext"), b"").unwrap();
            std::fs::write(dir.join("Sub").join("Short.TXT"), b"").unwrap();
            // 1160-1165 a buffer too small: the length needed with the terminator, untouched
            let name = b"Sub\\longfilename.longext\0";
            put_a(&mut ctx, 0x2000, name);
            put_a(&mut ctx, 0x3000, &[0; 8]);
            assert_eq!(
                GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 4),
                name.len() as u32
            );
            assert_eq!(ctx.memory.read::<u8>(0x3000), 0);
            // Fitting: the length without it. A long name stays as written; an 8.3 one takes
            // the spelling on disk (RtlIsNameLegalDOS8Dot3, then FindFirstFile's cFileName).
            put_a(&mut ctx, 0x2000, b"sub\\longfilename.longext\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 24);
            assert_eq!(get_a(&ctx, 0x3000, 25), b"Sub\\longfilename.longext\0");
            put_a(&mut ctx, 0x2000, b"sub\\.\\short.txt\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 260), 15);
            assert_eq!(get_a(&ctx, 0x3000, 16), b"Sub\\.\\Short.TXT\0");
            // 1168-1184 a "\\?\" path comes back as given (Wine's UNC branch).
            put_a(&mut ctx, 0x2000, b"\\\\?\\C:\\x\0");
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0, 0), 10);
            assert_eq!(GetLongPathNameA(&mut ctx, 0x2000, 0x3000, 4), 10);
            let wname = w("sub\\short.txt");
            put_w(&mut ctx, 0x2000, &wname);
            ctx.memory.write::<u16>(0x2000 + 2 * wname.len() as u32, 0);
            assert_eq!(GetLongPathNameW(&mut ctx, 0x2000, 0x3000, 260), 13);
            assert_eq!(get_w(&ctx, 0x3000, 14), {
                let mut v = w("Sub\\Short.TXT");
                v.push(0);
                v
            });
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- environ.c test_ExpandEnvironmentStringsA (471-632)

// provenance: wine-data dlls/kernel32/tests/environ.c test_ExpandEnvironmentStringsA (LGPL-2.1-or-later)
#[test]
fn push_expand_environment_strings_follow_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::push_expand_environment_strings_follow_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (buf, out) = (0x2000u32, 0x3000u32);
            let set = |ctx: &mut runtime::Context, n: &[u8], v: Option<&[u8]>| {
                put_a(ctx, 0x5000, n);
                if let Some(v) = v {
                    put_a(ctx, 0x5100, v);
                }
                assert!(SetEnvironmentVariableA(
                    ctx,
                    Ptr::new(0x5000),
                    Ptr::new(if v.is_some() { 0x5100 } else { 0 })
                ));
            };
            set(&mut ctx, b"EnvVar\0", Some(b"Long long value\0"));
            // 541-543 a NULL source: 1 (Wine's answer among the accepted ones)
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, 0, out, 256), 1);
            // 546-570 the size needed: strlen + 2 (win2k-and-later's; Wine)
            put_a(&mut ctx, buf, b"%EnvVar%\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, 0, 0), 17);
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 0), 17);
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 12), 17);
            // 572-578 a buffer of that size
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 17), 16);
            assert_eq!(get_a(&ctx, out, 16), b"Long long value\0");
            // 580-586 an unset variable stays as written
            put_a(&mut ctx, buf, b"%NotAnEnvVar%\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 256), 14);
            assert_eq!(get_a(&ctx, out, 14), b"%NotAnEnvVar%\0");
            // 588-591 a large buffer
            put_a(&mut ctx, buf, b"12345\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, buf, out, 0x8000), 6);
            assert_eq!(get_a(&ctx, out, 6), b"12345\0");
            // 602-611 a value referencing another isn't expanded again
            set(&mut ctx, b"IndirectVar\0", Some(b"Foo%EnvVar%Bar\0"));
            put_a(&mut ctx, buf, b"Indirect-%IndirectVar%-Indirect\0");
            let want = b"Indirect-Foo%EnvVar%Bar-Indirect\0";
            assert_eq!(
                ExpandEnvironmentStringsA(&mut ctx, buf, out, 256),
                want.len() as u32
            );
            assert_eq!(get_a(&ctx, out, want.len()), want);
            set(&mut ctx, b"IndirectVar\0", None);
            set(&mut ctx, b"EnvVar\0", None);

            set(&mut ctx, b"TVAR\0", Some(b"WINE\0"));
            // 617-621
            put_w(&mut ctx, buf, &w("Long long value"));
            ctx.memory.write::<u16>(buf + 30, 0);
            set_last_error(0xdeadbeef);
            assert_eq!(ExpandEnvironmentStringsW(&mut ctx, buf, 0, 0), 16);
            assert_eq!(last_error(), 0xdeadbeef);
            // 488-536 the table, 623-632 its loop
            let tests: &[(&str, &str, u32, u32)] = &[
                ("Long long value", "", 0, 17),
                ("Long long value", "", 1, 17),
                ("Long long value", "", 2, 17),
                ("Long long value", "", 3, 17),
                ("Long long value", "", 15, 17),
                ("Long long value", "", 16, 17),
                ("Long long value", "Long long value", 17, 16),
                ("%TVAR% long long", "", 0, 16),
                ("%TVAR% long long", "", 1, 16),
                ("%TVAR% long long", "", 2, 16),
                ("%TVAR% long long", "", 4, 16),
                ("%TVAR% long long", "", 5, 16),
                ("%TVAR% long long", "", 6, 16),
                ("%TVAR% long long", "", 7, 16),
                ("%TVAR% long long", "", 15, 16),
                ("%TVAR% long long", "WINE long long", 16, 15),
                ("%TVAR%%TVAR% long", "", 4, 15),
                ("%TVAR%%TVAR% long", "", 5, 15),
                ("%TVAR%%TVAR% long", "", 6, 15),
                ("%TVAR%%TVAR% long", "", 8, 15),
                ("%TVAR%%TVAR% long", "", 9, 15),
                ("%TVAR%%TVAR% long", "", 10, 15),
                ("%TVAR%%TVAR% long", "", 14, 15),
                ("%TVAR%%TVAR% long", "WINEWINE long", 15, 14),
                ("%TVAR% %TVAR% long", "", 5, 16),
                ("%TVAR% %TVAR% long", "", 6, 16),
                ("%TVAR% %TVAR% long", "", 8, 16),
                ("%TVAR% %TVAR% long", "", 9, 16),
                ("%TVAR% %TVAR% long", "", 10, 16),
                ("%TVAR% %TVAR% long", "", 11, 16),
                ("%TVAR% %TVAR% long", "", 12, 16),
                ("%TVAR% %TVAR% long", "", 14, 16),
                ("%TVAR% %TVAR% long", "", 15, 16),
                ("%TVAR% %TVAR% long", "WINE WINE long", 16, 15),
                ("%TVAR2% long long", "", 1, 19),
                ("%TVAR2% long long", "", 2, 19),
                ("%TVAR2% long long", "", 4, 19),
                ("%TVAR2% long long", "", 7, 19),
                ("%TVAR2% long long", "", 8, 19),
                ("%TVAR2% long long", "", 9, 19),
                ("%TVAR2% long long", "", 10, 19),
                ("%TVAR2% long long", "", 18, 19),
                ("%TVAR2% long long", "%TVAR2% long long", 19, 18),
                ("%TVAR long long", "", 1, 17),
                ("%TVAR long long", "", 2, 17),
                ("%TVAR long long", "", 3, 17),
                ("%TVAR long long", "", 15, 17),
                ("%TVAR long long", "", 16, 17),
                ("%TVAR long long", "%TVAR long long", 17, 16),
            ];
            for (i, &(input, expected, count_in, count_out)) in tests.iter().enumerate() {
                let mut z = input.as_bytes().to_vec();
                z.push(0);
                put_a(&mut ctx, buf, &z);
                put_a(&mut ctx, out, b"abcdefghijklmnopqrstuv\0");
                set_last_error(0xdeadbeef);
                let ret = ExpandEnvironmentStringsA(&mut ctx, buf, out, count_in);
                assert_eq!(ret, count_out, "test {i}");
                assert_eq!(last_error(), 0xdeadbeef, "test {i}");
                let mut want = expected.as_bytes().to_vec();
                want.push(0);
                assert_eq!(get_a(&ctx, out, want.len()), want, "test {i}");
            }
            set(&mut ctx, b"TVAR\0", None);
        },
    );
}

// ---- file.c test_SetFileTime (6379-6418), test_CopyFileA (808-813); kernelbase CompareFileTime

// provenance: wine-data dlls/kernel32/tests/file.c test_SetFileTime, test_CopyFileA (LGPL-2.1-or-later)
#[test]
fn push_file_times_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_file_times_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("pushftime");
            let (name, copy, data) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, name, b"pfx.tmp\0");
            put_a(&mut ctx, copy, b"pfx2.tmp\0");
            put_a(&mut ctx, data, b"pfx\0\0\0");
            let (ft1, ft2, n) = (0x2400u32, 0x2408u32, 0x2410u32);
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(name),
                0x4000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(data),
                    8,
                    Ptr::new(n),
                    Ptr::new(0)
                ),
                0
            );
            // 6400-6408 a write time 60 s earlier reads back changed
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            let t1 = ctx.memory.read::<u64>(ft1);
            assert_ne!(t1, 0);
            ctx.memory.write::<u64>(ft2, t1 - 600_000_000);
            assert!(SetFileTime(&mut ctx, f, 0, 0, ft2));
            ctx.memory.write::<u64>(ft2, 0);
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft2)
            ));
            let t2 = ctx.memory.read::<u64>(ft2);
            assert_ne!(t1, t2);
            assert_eq!(t2, t1 - 600_000_000);
            // 6410-6417 all ones leaves it
            ctx.memory.write::<u64>(ft1, u64::MAX);
            assert!(SetFileTime(&mut ctx, f, 0, 0, ft1));
            ctx.memory.write::<u64>(ft1, 0);
            assert!(GetFileTime(
                &mut ctx,
                f,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(ctx.memory.read::<u64>(ft1), t2);
            assert!(CloseHandle(&mut ctx, f));
            // 808-813 a copy has the source's write time (CompareFileTime 0)
            assert!(CopyFileA(&mut ctx, Ptr::new(name), Ptr::new(copy), false));
            let g = CreateFileA(
                &mut ctx,
                Ptr::new(copy),
                0x8000_0000,
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!g.is_invalid());
            assert!(GetFileTime(
                &mut ctx,
                g,
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(CompareFileTime(&mut ctx, ft1, ft2), 0);
            assert!(CloseHandle(&mut ctx, g));
            // kernelbase CompareFileTime: high dword, then low; a NULL pointer is -1
            ctx.memory.write::<u64>(ft1, 0x1_0000_0000);
            ctx.memory.write::<u64>(ft2, 0x0_ffff_ffff);
            assert_eq!(CompareFileTime(&mut ctx, ft1, ft2), 1);
            assert_eq!(CompareFileTime(&mut ctx, ft2, ft1), -1);
            assert_eq!(CompareFileTime(&mut ctx, 0, ft1), -1);
            assert_eq!(CompareFileTime(&mut ctx, ft1, 0), -1);
            // A handle that isn't a file: ERROR_INVALID_HANDLE
            assert!(!GetFileTime(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234),
                Ptr::new(0),
                Ptr::new(0),
                Ptr::new(ft1)
            ));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}

// ---- virtual.c test_IsBadReadPtr (1744-1773), test_IsBadWritePtr (1775-1800)

// provenance: wine-data dlls/kernel32/tests/virtual.c test_IsBadReadPtr, test_IsBadWritePtr (LGPL-2.1-or-later)
#[test]
fn push_is_bad_ptr_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_is_bad_ptr_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for f in [IsBadReadPtr, IsBadWritePtr] {
                assert!(!f(&mut ctx, 0, 0));
                assert!(f(&mut ctx, 0, 1));
                assert!(!f(&mut ctx, 0xdead_beef, 0));
                assert!(f(&mut ctx, 0xdead_beef, 1));
                assert!(!f(&mut ctx, 0x2000, 0));
                assert!(!f(&mut ctx, 0x2000, 1));
            }
        },
    );
}

// ---- thread.c test_thread_processor (911-925); ntdll NtSetInformationProcess

// provenance: wine-data dlls/kernel32/tests/thread.c test_thread_processor (LGPL-2.1-or-later)
#[test]
fn push_affinity_masks_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_affinity_masks_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = GetCurrentThread(&mut ctx).to_raw();
            assert!(GetProcessAffinityMask(&mut ctx, u32::MAX, 0x2000, 0x2004));
            let process_mask = ctx.memory.read::<u32>(0x2000);
            assert_eq!(
                SetThreadAffinityMask(&mut ctx, me, process_mask),
                process_mask
            );
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, process_mask + 1), 0);
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, u32::MAX), process_mask);
            set_last_error(0xdeadbeef);
            assert_eq!(SetThreadAffinityMask(&mut ctx, me, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            let system_mask = ctx.memory.read::<u32>(0x2004);
            assert!(SetProcessAffinityMask(&mut ctx, u32::MAX, system_mask));
            set_last_error(0xdeadbeef);
            assert!(!SetProcessAffinityMask(&mut ctx, u32::MAX, 0));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(!SetProcessAffinityMask(
                &mut ctx,
                u32::MAX,
                system_mask << 1
            ));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        },
    );
}

// ---- mailslot.c test_mailslot (86-91), pipe.c (2692-2697): I/O on INVALID_HANDLE_VALUE

// provenance: wine-data dlls/kernel32/tests/mailslot.c test_mailslot, dlls/kernel32/tests/pipe.c (LGPL-2.1-or-later)
#[test]
fn push_io_on_bad_handles_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::push_io_on_bad_handles_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let bad = crate::HANDLE::from_raw(u32::MAX);
            ctx.memory.write::<u32>(0x2100, 0xdead_beef);
            set_last_error(0xdeadbeef);
            assert!(!ReadFile(
                &mut ctx,
                bad,
                Ptr::new(0x2000),
                0,
                Ptr::new(0x2100),
                Ptr::new(0)
            ));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(ctx.memory.read::<u32>(0x2100), 0);
            // The same NtWriteFile/NtSetInformationFile failure for the others.
            set_last_error(0xdeadbeef);
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    0x1234,
                    Ptr::new(0x2000),
                    1,
                    Ptr::new(0x2100),
                    Ptr::new(0)
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(0xdeadbeef);
            assert!(!SetEndOfFile(&mut ctx, bad));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

// ---- pipe.c test_CreatePipe (1542-1612); PeekNamedPipe and the closed-end errors

// provenance: wine-data dlls/kernel32/tests/pipe.c test_CreatePipe (LGPL-2.1-or-later)
#[test]
fn push_anonymous_pipes_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::push_anonymous_pipes_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (pr, pw, n) = (0x2000u32, 0x2004u32, 0x2008u32);
            let (src, dst) = (0x10000u32, 0x20000u32);
            let h =
                |ctx: &runtime::Context, p: u32| crate::HANDLE::from_raw(ctx.memory.read::<u32>(p));
            let name = b"\\\\.\\pipe\\TestPipe\0";
            put_a(&mut ctx, src, name);
            let write = |ctx: &mut runtime::Context, w: crate::HANDLE, len: u32| {
                WriteFile(
                    ctx,
                    w.to_raw(),
                    Ptr::new(src),
                    len,
                    Ptr::new(n),
                    Ptr::new(0),
                ) != 0
            };
            let read = |ctx: &mut runtime::Context, r: crate::HANDLE, len: u32| {
                ReadFile(ctx, r, Ptr::new(dst), len, Ptr::new(n), Ptr::new(0))
            };
            // write then read
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 0));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert_eq!(GetFileType(&mut ctx, r.to_raw()), 3); // FILE_TYPE_PIPE
            assert!(write(&mut ctx, w, name.len() as u32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            // PeekNamedPipe sees the data without taking it.
            assert!(PeekNamedPipe(
                &mut ctx,
                r.to_raw(),
                0x3000,
                4,
                0x2010,
                0x2014,
                0x2018
            ));
            assert_eq!(
                (
                    ctx.memory.read::<u32>(0x2010),
                    ctx.memory.read::<u32>(0x2014),
                    ctx.memory.read::<u32>(0x2018)
                ),
                (4, name.len() as u32, 0)
            );
            assert_eq!(get_a(&ctx, 0x3000, 4), b"\\\\.\\");
            assert!(read(&mut ctx, r, 32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            assert_eq!(get_a(&ctx, dst, name.len()), name);
            assert!(CloseHandle(&mut ctx, w));
            assert!(CloseHandle(&mut ctx, r));
            // data written before the write end closed still reads; then the pipe is
            // broken
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 0));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert!(write(&mut ctx, w, name.len() as u32));
            assert!(CloseHandle(&mut ctx, w));
            assert!(read(&mut ctx, r, 32));
            assert_eq!(ctx.memory.read::<u32>(n), name.len() as u32);
            set_last_error(0xdeadbeef);
            assert!(!read(&mut ctx, r, 32));
            assert_eq!(last_error(), 109); // ERROR_BROKEN_PIPE
            assert!(!PeekNamedPipe(&mut ctx, r.to_raw(), 0, 0, 0, 0, 0));
            assert_eq!(last_error(), 109);
            assert!(CloseHandle(&mut ctx, r));
            // 32768 bytes in one write, one read
            let size = 32768u32;
            let pattern: Vec<u8> = (0..size).map(|i| i as u8).collect();
            put_a(&mut ctx, src, &pattern);
            assert!(CreatePipe(&mut ctx, pr, pw, 0, size + 24));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            assert!(write(&mut ctx, w, size));
            assert_eq!(ctx.memory.read::<u32>(n), size);
            assert!(CloseHandle(&mut ctx, w));
            assert!(read(&mut ctx, r, size));
            assert_eq!(ctx.memory.read::<u32>(n), size);
            assert_eq!(get_a(&ctx, dst, size as usize), pattern);
            assert!(!read(&mut ctx, r, 32));
            assert!(CloseHandle(&mut ctx, r));
            // A write with the read end closed: ERROR_NO_DATA; each end refuses the other's
            // direction: ERROR_ACCESS_DENIED.
            assert!(CreatePipe(&mut ctx, pr, pw, 0, 1));
            let (r, w) = (h(&ctx, pr), h(&ctx, pw));
            set_last_error(0xdeadbeef);
            assert!(!read(&mut ctx, w, 1));
            assert_eq!(last_error(), 5);
            assert!(!write(&mut ctx, r, 1));
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, r));
            assert!(!write(&mut ctx, w, 1));
            assert_eq!(last_error(), 232);
            assert!(CloseHandle(&mut ctx, w));
            // Not a pipe: ERROR_INVALID_HANDLE
            assert!(!PeekNamedPipe(&mut ctx, 0x1234, 0, 0, 0, 0, 0));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

// provenance: clean (expected values: dlls/kernelbase/file.c SetFilePointerEx's checks and the
// Wine 12 wtrace sequence seq_kernel32, issue 0811)
/// Issue 0811: a move before the start of the file (FILE_BEGIN negative, FILE_CURRENT or
/// FILE_END past the start) is INVALID_SET_FILE_POINTER with ERROR_NEGATIVE_SEEK, the position
/// unchanged; FILE_END works from the end of file.
#[test]
fn set_file_pointer_negative_seek_follows_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_file_pointer_negative_seek_follows_wine"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = own_dir("negseek");
            put_a(&mut ctx, 0x2000, b"seek.tmp\0");
            put_a(&mut ctx, 0x2100, b"0123456789");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0xc000_0000,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(0x2100),
                    10,
                    Ptr::new(0x2200),
                    Ptr::new(0)
                ),
                0
            );
            let seek = |ctx: &mut runtime::Context, d: i32, m: MoveMethod| {
                set_last_error(0xdeadbeef);
                (SetFilePointer(ctx, f, d, Ptr::new(0), Ok(m)), last_error())
            };
            assert_eq!(seek(&mut ctx, 4, MoveMethod::FILE_BEGIN), (4, 0xdeadbeef));
            assert_eq!(
                seek(&mut ctx, -5, MoveMethod::FILE_CURRENT),
                (u32::MAX, 131)
            );
            assert_eq!(seek(&mut ctx, -1, MoveMethod::FILE_BEGIN), (u32::MAX, 131));
            assert_eq!(seek(&mut ctx, -11, MoveMethod::FILE_END), (u32::MAX, 131));
            // The failures left it at 4.
            assert_eq!(seek(&mut ctx, 0, MoveMethod::FILE_CURRENT), (4, 0xdeadbeef));
            assert_eq!(seek(&mut ctx, -3, MoveMethod::FILE_END), (7, 0xdeadbeef));
            assert_eq!(
                seek(&mut ctx, -7, MoveMethod::FILE_CURRENT),
                (0, 0xdeadbeef)
            );
            assert!(CloseHandle(&mut ctx, f));
            std::fs::remove_dir_all(&dir).unwrap();
        },
    );
}
