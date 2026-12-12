//! CharLowerA, CharUpperA, CharPrevA and CharPrevExA.
// provenance: wine-data dlls/user32/tests/wsprintf.c CharPrevATest (its case table, attribution only)

use crate::test_util::{context, context_of};
use crate::user32::{CharLowerA, CharPrevA, CharPrevExA, CharUpperA};

/// Windows-1252's case pairs map both ways in the ANSI functions (MultiByteToWideChar(CP_ACP),
/// the Unicode case map, WideCharToMultiByte(CP_ACP)): ASCII, Š/š (0x8a/0x9a), Œ/œ (0x8c/0x9c),
/// Ž/ž (0x8e/0x9e), Ÿ/ÿ (0x9f/0xff), À-Þ/à-þ except ×/÷ (0xd7/0xf7).
#[test]
fn char_case_a_maps_cp1252_pairs() {
    let mut ctx = context();
    for (u, l) in [
        (b'A', b'a'),
        (b'Z', b'z'),
        (0x8a, 0x9a),
        (0x8c, 0x9c),
        (0x8e, 0x9e),
        (0x9f, 0xff),
        (0xc0, 0xe0),
        (0xc9, 0xe9),
        (0xde, 0xfe),
    ] {
        assert_eq!(CharLowerA(&mut ctx, u as u32), l as u32, "lower {u:#x}");
        assert_eq!(CharUpperA(&mut ctx, l as u32), u as u32, "upper {l:#x}");
    }
    // (0x81, 0x8d, 0x8f, 0x90 and 0x9d: undefined in 1252, U+0081 etc. both ways. 0x83 'ƒ'
    // uppercases to U+0191, which has no 1252 byte: Wine's WideCharToMultiByte(CP_ACP, 0)
    // best-fits it back to 0x83, and Windows leaves 0x83.)
    for b in [
        b'1', b' ', 0xd7, 0xf7, 0x80, 0x81, 0x83, 0x8d, 0x8f, 0x90, 0x9d, 0xdf, 0xb5,
    ] {
        assert_eq!(CharLowerA(&mut ctx, b as u32), b as u32);
        assert_eq!(CharUpperA(&mut ctx, b as u32), b as u32);
    }
}

/// Wine's wsprintf.c CharLowerTest/CharUpperTest: a character (high word zero) comes back as a
/// character: the high word stays zero for every byte.
#[test]
fn char_case_a_character_results_are_16_bit() {
    let mut ctx = context();
    for i in 0..256u32 {
        assert_eq!(CharLowerA(&mut ctx, i) >> 16, 0, "{i:#x}");
        assert_eq!(CharUpperA(&mut ctx, i) >> 16, 0, "{i:#x}");
    }
}

/// A string is mapped in place and returned.
#[test]
fn char_case_a_maps_a_string_in_place() {
    // (Past 0x10000: a lower address is a character.)
    let mut ctx = context_of(0x2_0000);
    let p = 0x1_0000;
    ctx.memory.write::<[u8; 8]>(p, *b"Caf\xc9 x\0\0");
    assert_eq!(CharUpperA(&mut ctx, p), p);
    assert_eq!(ctx.memory.read::<[u8; 8]>(p), *b"CAF\xc9 X\0\0");
    assert_eq!(CharLowerA(&mut ctx, p), p);
    assert_eq!(ctx.memory.read::<[u8; 8]>(p), *b"caf\xe9 x\0\0");
}

/// Wine: CharLowerA/CharUpperA measure the string inside __TRY: a string running off mapped
/// memory changes nothing and fails with ERROR_INVALID_PARAMETER, NULL.
#[test]
fn char_case_a_string_off_the_end_fails_unchanged() {
    let mut ctx = context_of(0x2_0000);
    let end = ctx.memory.bytes.len() as u32;
    let p = end - 3;
    ctx.memory.write::<[u8; 3]>(p, *b"abc");
    crate::kernel32::set_last_error(0);
    assert_eq!(CharUpperA(&mut ctx, p), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);
    assert_eq!(ctx.memory.read::<[u8; 3]>(p), *b"abc");
}

/// Wine's wsprintf.c CharPrevATest's cases (expected values from Wine's test).
#[test]
fn char_prev_a_as_wine() {
    let mut ctx = context();
    let foobar = 0x2000u32;
    ctx.memory.write::<[u8; 9]>(foobar, *b"foobar\0r\0");
    let dbcs1 = 0x2100u32;
    ctx.memory
        .write::<[u8; 7]>(dbcs1, [0xa1, b'A', 0xa1, b'B', 0xa1, 0, b'C']);
    let dbcs2 = 0x2200u32;
    ctx.memory
        .write::<[u8; 7]>(dbcs2, [0x83, b'A', 0x83, b'B', 0x83, 0, b'C']);
    // (start, current, previous, code page; 0: CharPrevA too)
    let cases = [
        (foobar, foobar + 5, foobar + 4, 0),
        (foobar, foobar + 6, foobar + 5, 0),
        (foobar, foobar + 7, foobar + 6, 0),
        (foobar, foobar, foobar, 0),
        (foobar + 1, foobar, foobar, 0),
        (foobar, 0, 0, 0),
        (0, foobar + 5, foobar + 4, 0),
        (1, foobar + 5, foobar + 4, 0),
        (dbcs1, dbcs1 + 1, dbcs1, 936),
        (dbcs2, dbcs2 + 1, dbcs2, 949),
        (dbcs2, dbcs2 + 1, dbcs2, 950),
        (dbcs1, dbcs1 + 2, dbcs1, 936),
        (dbcs2, dbcs2 + 2, dbcs2, 949),
        (dbcs2, dbcs2 + 2, dbcs2, 950),
        (dbcs1, dbcs1 + 3, dbcs1 + 2, 936),
        (dbcs2, dbcs2 + 3, dbcs2 + 2, 949),
        (dbcs2, dbcs2 + 3, dbcs2 + 2, 950),
        (dbcs1, dbcs1 + 6, dbcs1 + 4, 936),
        (dbcs2, dbcs2 + 6, dbcs2 + 4, 949),
        (dbcs2, dbcs2 + 6, dbcs2 + 4, 950),
    ];
    for (i, (start, cur, prev, cp)) in cases.into_iter().enumerate() {
        if cp == 0 {
            assert_eq!(CharPrevA(&mut ctx, start, cur), prev, "{i}: CharPrevA");
        }
        assert_eq!(
            CharPrevExA(&mut ctx, cp, start, cur, 0),
            prev,
            "{i}: CharPrevExA"
        );
    }
}
