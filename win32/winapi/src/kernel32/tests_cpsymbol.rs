//! CP_SYMBOL (42) conversions (issue 1660). Expected values: Wine 12 (dlls/kernelbase/locale.c
//! mbstowcs_cpsymbol and wcstombs_cpsymbol: bytes below 0x20 are themselves, the others
//! U+F000 + the byte; back, U+F020..U+F0FF are the low byte and anything else
//! ERROR_NO_UNICODE_TRANSLATION; flags are ERROR_INVALID_FLAGS) and its tests
//! (dlls/kernel32/tests/codepage.c 272-310: a default character or a used-default flag is
//! ERROR_INVALID_PARAMETER for CP_SYMBOL).
// Ported from Wine's dlls/kernel32/tests/codepage.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::context;

const CP_SYMBOL: u32 = 42;
const SRC: u32 = 0x1000;
const DST: u32 = 0x2000;
const USED: u32 = 0x3000;

#[test]
fn cp_symbol_maps_to_the_private_use_area() {
    let mut ctx = context();
    let bytes = [0x01u8, 0x1f, 0x20, 0x41, 0x80, 0xff];
    crate::guest::write_bytes(&mut ctx.memory, SRC, &bytes);
    let n = MultiByteToWideChar(&mut ctx, CP_SYMBOL, 0, Ptr::new(SRC), 6, Ptr::new(DST), 6);
    assert_eq!(n, 6);
    let wide: Vec<u16> = (0..6)
        .map(|i| ctx.memory.read::<u16>(DST + 2 * i))
        .collect();
    assert_eq!(wide, [0x01, 0x1f, 0xf020, 0xf041, 0xf080, 0xf0ff]);

    // And back.
    let n = WideCharToMultiByte(
        &mut ctx,
        CP_SYMBOL,
        0,
        Ptr::new(DST),
        6,
        Ptr::new(SRC + 0x100),
        6,
        Ptr::new(0),
        Ptr::new(0),
    );
    assert_eq!(n, 6);
    let back: Vec<u8> = (0..6)
        .map(|i| ctx.memory.read::<u8>(SRC + 0x100 + i))
        .collect();
    assert_eq!(back, bytes);

    // A character outside U+F020..U+F0FF (and not below 0x20) has no byte.
    ctx.memory.write::<u16>(DST, u16::from(b'A'));
    set_last_error(0xdead_beef);
    let n = WideCharToMultiByte(
        &mut ctx,
        CP_SYMBOL,
        0,
        Ptr::new(DST),
        1,
        Ptr::new(SRC + 0x100),
        6,
        Ptr::new(0),
        Ptr::new(0),
    );
    assert_eq!((n, last_error()), (0, 1113)); // ERROR_NO_UNICODE_TRANSLATION
}

#[test]
fn cp_symbol_refuses_flags_and_default_chars() {
    let mut ctx = context();
    crate::guest::write_bytes(&mut ctx.memory, SRC, b"ab");
    set_last_error(0xdead_beef);
    let n = MultiByteToWideChar(&mut ctx, CP_SYMBOL, 1, Ptr::new(SRC), 2, Ptr::new(DST), 2);
    assert_eq!((n, last_error()), (0, 1004)); // ERROR_INVALID_FLAGS

    ctx.memory.write::<u16>(DST, 0xf041);
    ctx.memory.write::<u16>(DST + 2, 0xf042);
    let wc = |ctx: &mut runtime::Context, flags: u32, def: u32, used: u32| -> (i32, u32) {
        set_last_error(0xdead_beef);
        let n = WideCharToMultiByte(
            ctx,
            CP_SYMBOL,
            flags,
            Ptr::new(DST),
            2,
            Ptr::new(SRC + 0x100),
            2,
            Ptr::new(def),
            Ptr::new(used),
        );
        (n, last_error())
    };
    // codepage.c 284, 300: a default character, a used-default flag.
    assert_eq!(wc(&mut ctx, 0, SRC, 0), (0, 87));
    assert_eq!(wc(&mut ctx, 0, 0, USED), (0, 87));
    // codepage.c 306: flags with a used-default flag are ERROR_INVALID_FLAGS for CP_SYMBOL.
    assert_eq!(wc(&mut ctx, 1, 0, USED), (0, 1004));
}

/// Wine 12 wcstombs_cpsymbol (dlls/kernelbase/locale.c 2849-2862): a size query (no output
/// size) is srclen before any character is checked; with a buffer only the characters that fit
/// are checked, and a source longer than the buffer is ERROR_INSUFFICIENT_BUFFER (issue 1671).
#[test]
fn cp_symbol_size_query_checks_no_characters() {
    let mut ctx = context();
    ctx.memory.write::<u16>(DST, 0xf041);
    ctx.memory.write::<u16>(DST + 2, u16::from(b'A')); // no CP_SYMBOL byte
    let wc = |ctx: &mut runtime::Context, len: i32, out: u32, size: i32| -> (i32, u32) {
        set_last_error(0xdead_beef);
        let n = WideCharToMultiByte(
            ctx,
            CP_SYMBOL,
            0,
            Ptr::new(DST),
            len,
            Ptr::new(out),
            size,
            Ptr::new(0),
            Ptr::new(0),
        );
        (n, last_error())
    };
    assert_eq!(wc(&mut ctx, 2, 0, 0), (2, 0xdead_beef));
    // One byte of room: the bad character isn't reached, the buffer is too small.
    ctx.memory.write::<u8>(SRC + 0x100, 0);
    assert_eq!(wc(&mut ctx, 2, SRC + 0x100, 1), (0, 122)); // ERROR_INSUFFICIENT_BUFFER
    assert_eq!(ctx.memory.read::<u8>(SRC + 0x100), 0x41);
    // Room for both: the bad character fails the call after the good one is written.
    ctx.memory.write::<u8>(SRC + 0x100, 0);
    assert_eq!(wc(&mut ctx, 2, SRC + 0x100, 2), (0, 1113));
    assert_eq!(ctx.memory.read::<u8>(SRC + 0x100), 0x41);
}
