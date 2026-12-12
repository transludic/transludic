//! Code pages in MultiByteToWideChar / WideCharToMultiByte (issue 1467): CP_OEMCP is 437 (not
//! 1252), MB_USEGLYPHCHARS gives 437's glyphs, and WideCharToMultiByte writes best fits unless
//! WC_NO_BEST_FIT_CHARS, as Wine's tables and kernelbase/locale.c do.
// provenance: wine-data (expected values: Wine 12 nls/c_437.nls and c_1252.nls tables)

use super::*;
use crate::Ptr;
use crate::test_util::context;

const MB_USEGLYPHCHARS: u32 = 0x4;
const WC_NO_BEST_FIT_CHARS: u32 = 0x400;

fn mb_to_w(ctx: &mut runtime::Context, cp: u32, flags: u32, src: &[u8]) -> Vec<u16> {
    for (i, &b) in src.iter().enumerate() {
        ctx.memory.write::<u8>(0x2000 + i as u32, b);
    }
    let n = MultiByteToWideChar(
        ctx,
        cp,
        flags,
        Ptr::new(0x2000),
        src.len() as i32,
        Ptr::new(0x3000),
        64,
    );
    assert_eq!(n as usize, src.len());
    (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(0x3000 + 2 * i))
        .collect()
}

/// (bytes, used default) with "_" as the default character when `default`.
fn w_to_mb(
    ctx: &mut runtime::Context,
    cp: u32,
    flags: u32,
    src: &str,
    default: bool,
) -> (Vec<u8>, u32) {
    let units: Vec<u16> = src.encode_utf16().collect();
    for (i, &u) in units.iter().enumerate() {
        ctx.memory.write::<u16>(0x2000 + 2 * i as u32, u);
    }
    ctx.memory.write::<u8>(0x2800, b'_');
    ctx.memory.write::<u32>(0x2900, 7);
    let n = WideCharToMultiByte(
        ctx,
        cp,
        flags,
        Ptr::new(0x2000),
        units.len() as i32,
        Ptr::new(0x3000),
        64,
        Ptr::new(if default { 0x2800 } else { 0 }),
        Ptr::new(0x2900),
    );
    let out = (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(0x3000 + i))
        .collect();
    (out, ctx.memory.read::<u32>(0x2900))
}

#[test]
fn oem_code_page_is_437() {
    let mut ctx = context();
    let bytes = [0x80, 0x01, 0x82, 0xe1, 0xff, 0x7f, b'A'];
    assert_eq!(
        mb_to_w(&mut ctx, CP_OEMCP, 0, &bytes),
        [0x00c7, 0x0001, 0x00e9, 0x00df, 0x00a0, 0x007f, 0x0041]
    );
    assert_eq!(
        mb_to_w(&mut ctx, 437, MB_USEGLYPHCHARS, &bytes),
        [0x00c7, 0x263a, 0x00e9, 0x00df, 0x00a0, 0x2302, 0x0041]
    );
    // 1252 has no glyph table: the flag changes nothing.
    assert_eq!(
        mb_to_w(&mut ctx, CP_ACP, MB_USEGLYPHCHARS, &[0x80, 0x01]),
        [0x20ac, 0x0001]
    );
    // Its own bytes, glyphs and best fits ("À" as "A"), '?' for none ("€"), which is a use of
    // the default character.
    assert_eq!(
        w_to_mb(&mut ctx, CP_OEMCP, 0, "Ç☺éÀ€?", false),
        (vec![0x80, 0x01, 0x82, b'A', b'?', b'?'], 1)
    );
    // With a default character, best fits stay; what has no mapping is the default.
    assert_eq!(
        w_to_mb(&mut ctx, CP_OEMCP, 0, "Ç☺À€?", true),
        (vec![0x80, 0x01, b'A', b'_', b'?'], 1)
    );
    // WC_NO_BEST_FIT_CHARS: only characters that read back.
    assert_eq!(
        w_to_mb(&mut ctx, CP_OEMCP, WC_NO_BEST_FIT_CHARS, "Ç☺À", true),
        (vec![0x80, b'_', b'_'], 1)
    );
    assert_eq!(w_to_mb(&mut ctx, CP_OEMCP, 0, "Ç", true), (vec![0x80], 0));
}

#[test]
fn ansi_best_fit() {
    let mut ctx = context();
    assert_eq!(
        w_to_mb(&mut ctx, CP_ACP, 0, "Ł€\u{263a}", false),
        (vec![b'L', 0x80, b'?'], 1)
    );
    assert_eq!(
        w_to_mb(&mut ctx, CP_ACP, WC_NO_BEST_FIT_CHARS, "Ł€", false),
        (vec![b'?', 0x80], 1)
    );
}
