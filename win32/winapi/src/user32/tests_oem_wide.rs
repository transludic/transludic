//! CharToOemW/CharToOemBuffW and OemToCharW/OemToCharBuffW: Unicode <-> OEM (code page 437).
//! Expected values ported from Wine's dlls/user32/tests/text.c test_CharToOem_OemToChar (a NULL
//! source or destination is FALSE; "Hello World" both ways; CharToOemBuffW writes as many bytes
//! as it reads, embedded NULs included, with '_' for a character 437 lacks; OemToCharBuffW uses
//! the glyph characters, MB_USEGLYPHCHARS) and the facts of code page 437 (0x82 is U+00E9,
//! 0x81 U+00FC, 0xB0 U+2591, and its glyph for 0x01 is U+263A).

use crate::{test_util::context_of, user32::*};

const SRC: u32 = 0x1000;
const DST: u32 = 0x2000;

fn put_w(ctx: &mut runtime::Context, at: u32, s: &[u16]) {
    for (i, &c) in s.iter().enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
}

fn read_b(ctx: &runtime::Context, at: u32, n: u32) -> Vec<u8> {
    (0..n).map(|i| ctx.memory.read::<u8>(at + i)).collect()
}

fn read_w(ctx: &runtime::Context, at: u32, n: u32) -> Vec<u16> {
    (0..n).map(|i| ctx.memory.read::<u16>(at + 2 * i)).collect()
}

#[test]
fn char_to_oem_wide() {
    let mut ctx = context_of(0x1_0000);
    let ctx = &mut ctx;
    let hello: Vec<u16> = "Hello World\0".encode_utf16().collect();
    put_w(ctx, SRC, &hello);
    // NULL source or destination: FALSE.
    for (s, d) in [(0, 0), (SRC, 0), (0, DST)] {
        assert!(!CharToOemW(ctx, s, d));
        assert!(!CharToOemBuffW(ctx, s, d, 12));
    }
    assert!(CharToOemW(ctx, SRC, DST));
    assert_eq!(read_b(ctx, DST, 12), b"Hello World\0");
    for i in 0..16 {
        ctx.memory.write::<u8>(DST + i, 0xcc);
    }
    assert!(CharToOemBuffW(ctx, SRC, DST, 5));
    assert_eq!(read_b(ctx, DST, 6), b"Hello\xcc");

    // As many bytes as characters, NULs included; '_' for a character 437 lacks.
    put_w(ctx, SRC, &[0x00, 0x23, 0xe9, 0xfc, 0x2591, 0x5b57]);
    for i in 0..16 {
        ctx.memory.write::<u8>(DST + i, 0xcc);
    }
    assert!(CharToOemBuffW(ctx, SRC, DST, 6));
    assert_eq!(
        read_b(ctx, DST, 7),
        [0x00, 0x23, 0x82, 0x81, 0xb0, b'_', 0xcc]
    );
    // A zero length: TRUE, nothing written.
    assert!(CharToOemBuffW(ctx, SRC, DST + 8, 0));
    assert_eq!(read_b(ctx, DST + 8, 1), [0xcc]);
}

#[test]
fn oem_to_char_wide() {
    let mut ctx = context_of(0x1_0000);
    let ctx = &mut ctx;
    crate::guest::write_bytes(&mut ctx.memory, SRC, b"Hello World\0");
    for (s, d) in [(0, 0), (SRC, 0), (0, DST)] {
        assert!(!OemToCharW(ctx, s, d));
        assert!(!OemToCharBuffW(ctx, s, d, 12));
    }
    assert!(OemToCharW(ctx, SRC, DST));
    let want: Vec<u16> = "Hello World\0".encode_utf16().collect();
    assert_eq!(read_w(ctx, DST, 12), want);

    crate::guest::write_bytes(&mut ctx.memory, SRC, &[0x82, 0x81, 0xb0, 0x01, 0x00, 0x41]);
    for i in 0..8 {
        ctx.memory.write::<u16>(DST + 2 * i, 0xcccc);
    }
    assert!(OemToCharBuffW(ctx, SRC, DST, 6));
    assert_eq!(
        read_w(ctx, DST, 7),
        [0xe9, 0xfc, 0x2591, 0x263a, 0x00, 0x41, 0xcccc]
    );
}
