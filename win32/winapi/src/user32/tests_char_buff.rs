//! CharLowerBuffA/W and CharUpperBuffA/W. Expected values: Microsoft's documentation (the
//! buffer's `cchLength` characters are converted in place, NULs included, and the count is
//! returned) and Wine's dlls/kernelbase/string.c (a NULL buffer is 0; a zero length is 0 with
//! ERROR_INVALID_PARAMETER, from MultiByteToWideChar/LCMapStringW refusing an empty source); the
//! Windows-1252 case pairs as in charcase_tests.rs. Never this implementation's output.

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::context_of,
    user32::*,
};

const P: u32 = 0x1_0000;

#[test]
fn char_buff_a_maps_len_bytes_in_place() {
    let mut ctx = context_of(0x2_0000);
    ctx.memory.write::<[u8; 8]>(P, *b"AbC\0\xc9\x8aZz");
    // Six bytes: past the NUL, but not the last two.
    assert_eq!(CharLowerBuffA(&mut ctx, P, 6), 6);
    assert_eq!(ctx.memory.read::<[u8; 8]>(P), *b"abc\0\xe9\x9aZz");
    assert_eq!(CharUpperBuffA(&mut ctx, P, 8), 8);
    assert_eq!(ctx.memory.read::<[u8; 8]>(P), *b"ABC\0\xc9\x8aZZ");
    // (0xd7 '×' and 0x83 'ƒ' stay: no 1252 case partner.)
    ctx.memory.write::<[u8; 2]>(P, [0xd7, 0x83]);
    assert_eq!(CharUpperBuffA(&mut ctx, P, 2), 2);
    assert_eq!(ctx.memory.read::<[u8; 2]>(P), [0xd7, 0x83]);
}

#[test]
fn char_buff_w_maps_len_units_in_place() {
    let mut ctx = context_of(0x2_0000);
    let s: [u16; 6] = [b'A' as u16, 0x0100, 0x03a3, 0, b'Q' as u16, b'Q' as u16];
    ctx.memory.write::<[u16; 6]>(P, s);
    assert_eq!(CharLowerBuffW(&mut ctx, P, 5), 5);
    // 'A' -> 'a', U+0100 -> U+0101, U+03A3 'Σ' -> U+03C3 'σ', the NUL, 'Q' -> 'q'; the last 'Q'
    // is past the length.
    assert_eq!(
        ctx.memory.read::<[u16; 6]>(P),
        [b'a' as u16, 0x0101, 0x03c3, 0, b'q' as u16, b'Q' as u16]
    );
    assert_eq!(CharUpperBuffW(&mut ctx, P, 6), 6);
    assert_eq!(
        ctx.memory.read::<[u16; 6]>(P),
        [b'A' as u16, 0x0100, 0x03a3, 0, b'Q' as u16, b'Q' as u16]
    );
}

#[test]
fn char_buff_null_and_empty() {
    let mut ctx = context_of(0x2_0000);
    ctx.memory.write::<[u8; 2]>(P, *b"Ab");
    set_last_error(0xdeadbeef);
    assert_eq!(CharLowerBuffA(&mut ctx, 0, 5), 0);
    assert_eq!(CharUpperBuffW(&mut ctx, 0, 5), 0);
    assert_eq!(last_error(), 0xdeadbeef, "NULL: no error set");
    assert_eq!(CharLowerBuffA(&mut ctx, P, 0), 0);
    assert_eq!(last_error(), 87);
    set_last_error(0xdeadbeef);
    assert_eq!(CharLowerBuffW(&mut ctx, P, 0), 0);
    assert_eq!(last_error(), 87);
    assert_eq!(ctx.memory.read::<[u8; 2]>(P), *b"Ab", "nothing mapped");
}
