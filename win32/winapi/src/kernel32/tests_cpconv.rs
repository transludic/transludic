//! MultiByteToWideChar/WideCharToMultiByte: UTF-7 both ways, code page 936 through its table,
//! code page and flag validation, and the used-default flag when the buffer runs out.
//! Expected values: Wine's dlls/kernel32/tests/codepage.c (the lines cited at each check).
// Ported from Wine's dlls/kernel32/tests/codepage.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::context;

const CP_ACP: u32 = 0;
const CP_UTF7: u32 = 65000;
const CP_UTF8: u32 = 65001;
const SRC: u32 = 0x1000;
const DST: u32 = 0x2000;
const DEF: u32 = 0x3000;
const USED: u32 = 0x3100;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;

/// MultiByteToWideChar of `src` (its first `srclen` bytes, or to its nul with -1) into a
/// destination of `dstlen` units pre-filled with 0x2323: (result, last error, the first 8 units).
fn mb(cp: u32, flags: u32, src: &[u8], srclen: i32, dstlen: i32) -> (i32, u32, Vec<u16>) {
    let mut ctx = context();
    crate::guest::write_bytes(&mut ctx.memory, SRC, src);
    for i in 0..16 {
        ctx.memory.write::<u16>(DST + 2 * i, 0x2323);
    }
    set_last_error(0xdead_beef);
    let dst = if dstlen == 0 { 0 } else { DST };
    let n = MultiByteToWideChar(
        &mut ctx,
        cp,
        flags,
        Ptr::new(SRC),
        srclen,
        Ptr::new(dst),
        dstlen,
    );
    let out = (0..8)
        .map(|i| ctx.memory.read::<u16>(DST + 2 * i))
        .collect();
    (n, last_error(), out)
}

/// WideCharToMultiByte of `src` into a destination of `dstlen` bytes pre-filled with '#', with
/// an optional default character and used-default flag: (result, last error, the destination
/// up to its first '#', the used flag).
fn wc(
    cp: u32,
    flags: u32,
    src: &[u16],
    srclen: i32,
    dstlen: i32,
    defchar: Option<&[u8]>,
    used: bool,
) -> (i32, u32, Vec<u8>, u32) {
    let mut ctx = context();
    for (i, u) in src.iter().enumerate() {
        ctx.memory.write::<u16>(SRC + 2 * i as u32, *u);
    }
    crate::guest::write_bytes(&mut ctx.memory, DST, &[b'#'; 32]);
    ctx.memory.write::<u32>(USED, 0xdead_beef);
    if let Some(d) = defchar {
        crate::guest::write_bytes(&mut ctx.memory, DEF, d);
    }
    set_last_error(0xdead_beef);
    let dst = if dstlen == 0 { 0 } else { DST };
    let n = WideCharToMultiByte(
        &mut ctx,
        cp,
        flags,
        Ptr::new(SRC),
        srclen,
        Ptr::new(dst),
        dstlen,
        Ptr::new(if defchar.is_some() { DEF } else { 0 }),
        Ptr::new(if used { USED } else { 0 }),
    );
    let out: Vec<u8> = (0..32)
        .map(|i| ctx.memory.read::<u8>(DST + i))
        .take_while(|&b| b != b'#')
        .collect();
    (n, last_error(), out, ctx.memory.read::<u32>(USED))
}

const HELLO: [u16; 12] = [72, 101, 108, 108, 111, 32, 87, 111, 114, 108, 100, 0];

#[test]
fn unknown_flags_and_code_pages_are_refused() {
    // codepage.c 219-245: an unknown flag is ERROR_INVALID_FLAGS; with an unknown code page
    // (0xdeadbeef) it is ERROR_INVALID_PARAMETER.
    assert_eq!(wc(CP_ACP, 0x100, &HELLO, -1, 12, None, false).0, 0);
    assert_eq!(
        wc(CP_ACP, 0x100, &HELLO, -1, 12, None, false).1,
        ERROR_INVALID_FLAGS
    );
    assert_eq!(
        wc(CP_ACP, 0x800, &HELLO, -1, 12, None, false).1,
        ERROR_INVALID_FLAGS
    );
    let (n, e, _) = mb(CP_ACP, 0x10, b"Hello World\0", -1, 12);
    assert_eq!((n, e), (0, ERROR_INVALID_FLAGS));
    let (n, e, _, _) = wc(0xdead_beef, 0x100, &HELLO, 12, 12, None, false);
    assert_eq!((n, e), (0, ERROR_INVALID_PARAMETER));
    let (n, e, _) = mb(0xdead_beef, 0x10, b"Hello World\0", 12, 12);
    assert_eq!((n, e), (0, ERROR_INVALID_PARAMETER));
    // codepage.c 312-316: CP_UTF8 with an unknown flag fails.
    assert_eq!(wc(CP_UTF8, 0x100, &HELLO, 12, 12, None, true).0, 0);
    // The known flags still convert.
    let (n, _, out) = mb(CP_ACP, 0x1 | 0x8, b"Hi\0", -1, 8);
    assert_eq!((n, &out[..3]), (3, &[72u16, 105, 0][..]));
}

#[test]
fn utf7_refuses_a_default_character_or_used_flag() {
    // codepage.c 272-310: CP_UTF7 with a default character or a used-default flag is
    // ERROR_INVALID_PARAMETER, before its flags are looked at.
    let (n, e, _, _) = wc(CP_UTF7, 0, &HELLO, 12, 12, Some(b"H"), false);
    assert_eq!((n, e), (0, ERROR_INVALID_PARAMETER));
    let (n, e, _, _) = wc(CP_UTF7, 0, &HELLO, 12, 12, None, true);
    assert_eq!((n, e), (0, ERROR_INVALID_PARAMETER));
    let (n, e, _, _) = wc(CP_UTF7, 1, &HELLO, 12, 12, None, true);
    assert_eq!((n, e), (0, ERROR_INVALID_PARAMETER));
    let (n, e, _, _) = wc(CP_UTF7, 1, &HELLO, 12, 12, None, false);
    assert_eq!((n, e), (0, ERROR_INVALID_FLAGS));
}

#[test]
fn utf7_encodes() {
    // codepage.c 640-735: a character outside the direct set is '+', its base64 and '-'; '+' is
    // "+-"; a buffer that ends early keeps what fitted and fails ERROR_INSUFFICIENT_BUFFER.
    let (n, _, out, _) = wc(CP_UTF7, 0, &[0x20, 0x0001, 0x20, 0], 4, 31, None, false);
    assert_eq!((n, out.as_slice()), (8, &b" +AAE- \0"[..]));
    let (n, _, out, _) = wc(
        CP_UTF7,
        0,
        &[0x20, u16::from(b'+'), 0x20, 0],
        4,
        31,
        None,
        false,
    );
    assert_eq!((n, out.as_slice()), (5, &b" +- \0"[..]));
    let (n, _, out, _) = wc(CP_UTF7, 0, &[0x2672, 0], 1, 31, None, false);
    assert_eq!((n, out.as_slice()), (5, &b"+JnI-"[..]));
    // A size query.
    assert_eq!(
        wc(CP_UTF7, 0, &[0x4f60, 0x597d, 0x5417, 0], -1, 0, None, false).0,
        11
    );
    let (n, e, out, _) = wc(CP_UTF7, 0, &[0x4f60, 0x597d, 0x5417, 0], -1, 9, None, false);
    assert_eq!(
        (n, e, out.as_slice()),
        (0, ERROR_INSUFFICIENT_BUFFER, &b"+T2BZfVQX"[..])
    );
    // No padded sextet without room for the '-'.
    let (n, e, out, _) = wc(CP_UTF7, 0, &[0x4f60, 0], -1, 4, None, false);
    assert_eq!(
        (n, e, out.as_slice()),
        (0, ERROR_INSUFFICIENT_BUFFER, &b"+T2"[..])
    );
    let (n, e, out, _) = wc(CP_UTF7, 0, &[u16::from(b'+'), 0], -1, 1, None, false);
    assert_eq!(
        (n, e, out.as_slice()),
        (0, ERROR_INSUFFICIENT_BUFFER, &b"+"[..])
    );
}

#[test]
fn utf7_decodes() {
    // codepage.c 840-1012.
    let (n, _, out) = mb(CP_UTF7, 0, b"+T2BZfQ-", 8, 8);
    assert_eq!((n, &out[..3]), (2, &[0x4f60u16, 0x597d, 0x2323][..]));
    let (n, _, out) = mb(CP_UTF7, 0, b"+T2A-hi", 5, 8);
    assert_eq!((n, &out[..2]), (1, &[0x4f60u16, 0x2323][..]));
    let (n, _, out) = mb(CP_UTF7, 0, b"+-hi", 2, 8);
    assert_eq!((n, &out[..2]), (1, &[u16::from(b'+'), 0x2323][..]));
    assert_eq!(mb(CP_UTF7, 0, b"+", 1, 8).0, 0);
    let (n, e, out) = mb(CP_UTF7, 0, b"+T2BZfQ-\0", -1, 1);
    assert_eq!(
        (n, e, &out[..2]),
        (0, ERROR_INSUFFICIENT_BUFFER, &[0x4f60u16, 0x2323][..])
    );
    let (n, e, out) = mb(CP_UTF7, 0, b"hello\0", -1, 2);
    assert_eq!(
        (n, e, &out[..3]),
        (0, ERROR_INSUFFICIENT_BUFFER, &[104u16, 101, 0x2323][..])
    );
    // A character outside base64 ends the run, dropping the unfinished pair (codepage.c 905+:
    // "+%c+AAA").
    let (n, _, out) = mb(CP_UTF7, 0, b"+!+AAA", 6, 8);
    assert_eq!((n, &out[..3]), (2, &[u16::from(b'!'), 0, 0x2323][..]));
    // Flags are ERROR_INVALID_FLAGS.
    assert_eq!(mb(CP_UTF7, 1, b"hi", 2, 8).1, ERROR_INVALID_FLAGS);
}

#[test]
fn cp936_converts_through_its_table() {
    // codepage.c 1225-1260: bf b4 is U+770B; a lead byte at the end is '?'.
    let buf = [0xbfu8, 0xb4, 0xc7, 0, b'x'];
    let (n, _, out) = mb(936, 0, &buf, 2, 1);
    assert_eq!((n, &out[..2]), (1, &[0x770bu16, 0x2323][..]));
    assert_eq!(mb(936, 0, &buf, 3, 0).0, 2);
    let (n, _, out) = mb(936, 0, &buf, 3, 2);
    assert_eq!((n, &out[..3]), (2, &[0x770bu16, 0x3f, 0x2323][..]));
    // A lead byte before a nul is '?' and the nul is kept (1280-1300).
    let (n, _, out) = mb(936, 0, &buf, 4, 3);
    assert_eq!((n, &out[..4]), (3, &[0x770bu16, 0x3f, 0, 0x2323][..]));
    // MB_ERR_INVALID_CHARS refuses the partial character (1262-1263, 1289, 1318).
    for len in [3, 4, 5] {
        let (n, e, _) = mb(936, 8, &buf, len, 0);
        assert_eq!((n, e), (0, ERROR_NO_UNICODE_TRANSLATION), "srclen {len}");
    }
}

#[test]
fn cp936_default_character_and_partial_characters() {
    // codepage.c 432-452: dbwcs2 with a two-byte default character a3 bf.
    let dbwcs2 = [0x7bb8u16, 0x3d, 0xc813, 0xac00, 0xb77d, 0];
    let def = [0xa3u8, 0xbf, 0];
    let (n, _, out, used) = wc(936, 0x200, &dbwcs2, -1, 31, Some(&def), true);
    assert_eq!(n, 10);
    assert_eq!(out, b"\xf3\xe7\x3d\xa3\xbf\xa3\xbf\xa3\xbf\0");
    assert_eq!(used, 1);
    // A two-byte character isn't split: nothing fits in one byte (441-442).
    let (n, e, out, used) = wc(936, 0, &dbwcs2, -1, 1, Some(&def), true);
    assert_eq!(
        (n, e, out.len(), used),
        (0, ERROR_INSUFFICIENT_BUFFER, 0, 0)
    );
    // Two bytes: the first character, and the used flag stays clear (450-451).
    let (n, e, out, used) = wc(936, 0, &dbwcs2, -1, 2, Some(&def), true);
    assert_eq!(
        (n, e, out.as_slice(), used),
        (0, ERROR_INSUFFICIENT_BUFFER, &b"\xf3\xe7"[..], 0)
    );
}

#[test]
fn used_default_covers_only_the_characters_converted() {
    // codepage.c 393-398: "Thрi" into one byte stores 'T', fails, and the Russian
    // character (which would take the default) wasn't reached.
    let wcs = [u16::from(b'T'), u16::from(b'h'), 1088, u16::from(b'i'), 0];
    let (n, e, out, used) = wc(1252, 0, &wcs, -1, 1, None, true);
    assert_eq!(
        (n, e, out.as_slice(), used),
        (0, ERROR_INSUFFICIENT_BUFFER, &b"T"[..], 0)
    );
    let (n, _, out, used) = wc(1252, 0, &wcs, -1, 31, None, true);
    assert_eq!((n, out.as_slice(), used), (5, &b"Th?i\0"[..], 1));
}
