//! GetDIBits into 1/4/8-bit DIBs: how each source pixel finds its index. Expected values from
//! Wine 12.0-rc1:
//! - dlls/win32u/dib.c NtGdiGetDIBitsInternal: the same depth with DIB_RGB_COLORS takes the
//!   source's colour table (copy_color_info); DIB_PAL_COLORS takes the DC palette's first 2^bpp
//!   entries, and fails (0) when fill_color_table_from_palette gets none
//!   (get_palette_entries of an empty palette is 0);
//! - dlls/win32u/dibdrv/primitives.c convert_to_1/4/8: 4 and 8 bits copy the source's indices
//!   when color_tables_match(dst, src) (4 bits: (cols + 1) / 2 bytes a row, memcpy); 1 bit
//!   never copies (each pixel's colour through rgb_to_pixel_mono: the first nearest entry); a
//!   32-bit BI_BITFIELDS source decodes its pixels through its masks (pixel_to_colorref_masks)
//!   and maps them with rgb_lookup_colortable;
//! - the default 8-bit table: dlls/gdi32/tests/bitmap.c test_GetDIBits (2383): the default
//!   palette's entries 0-9, the 6-6-... ramp, then entries 10-19 (red, DEFAULT_PALETTE 13, at
//!   index 249; blue, 16, at 252).

use super::*;
use crate::{Ptr, gdi32};

const SRC: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const INFO: u32 = 0x3f_2000;
const PAL: u32 = 0x3f_4000;
const PPV: u32 = 0x3f_5000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A BITMAPINFOHEADER at `at`, then `colors` (RGBQUADs, or three masks as their bytes);
/// biClrUsed `used`.
fn info(
    ctx: &mut Context,
    at: u32,
    (width, height, bpp, compression): (i32, i32, u16, u32),
    used: u32,
    colors: &[[u8; 4]],
) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&width.to_le_bytes());
    bi.extend_from_slice(&height.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    bi.extend_from_slice(&compression.to_le_bytes());
    bi.extend_from_slice(&[0; 12]);
    bi.extend_from_slice(&used.to_le_bytes());
    bi.extend_from_slice(&[0; 4]);
    for c in colors {
        bi.extend_from_slice(c);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bi));
}

/// A DIB section of the header at SRC, its stored bits `bits`.
fn section(ctx: &mut Context, dc: HDC, bits: &[u8]) -> HBITMAP {
    let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(SRC), 0, Ptr::new(PPV), 0, 0);
    assert!(!hbm.is_null());
    let at = ctx.memory.read::<u32>(PPV);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, bits));
    hbm
}

/// A logical palette of `entries` (red, green, blue) selected into `dc`.
fn select_palette(ctx: &mut Context, dc: HDC, entries: &[[u8; 3]]) {
    let mut lp = Vec::new();
    lp.extend_from_slice(&0x300u16.to_le_bytes());
    lp.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for &[r, g, b] in entries {
        lp.extend_from_slice(&[r, g, b, 0]);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, PAL, &lp));
    let hpal = gdi32::CreatePalette(ctx, PAL);
    assert!(!hpal.is_null());
    assert!(!gdi32::SelectPalette(ctx, dc, hpal, false).is_null());
}

fn out(ctx: &Context, n: u32) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, BITS_OUT, n as usize)
        .unwrap()
        .to_vec()
}

fn run(name: &str, f: fn(&mut Context, HDC)) {
    crate::test_util::in_own_process(name, || {
        let mut ctx = setup();
        let dc = gdi32::CreateCompatibleDC(&mut ctx, HDC::null());
        assert!(crate::guest::fill(&mut ctx.memory, BITS_OUT, 64, 0xaa));
        f(&mut ctx, dc);
    });
}

/// A 32-bit BI_BITFIELDS section with red in its low byte (R 0xff, G 0xff00, B 0xff0000):
/// its red pixel is red in an 8-bit DIB (default table index 249), not the blue a B, G, R, X
/// reading gives (252).
#[test]
fn bitfields_source_into_8_bits_decodes_its_masks() {
    run(
        concat!(
            module_path!(),
            "::bitfields_source_into_8_bits_decodes_its_masks"
        ),
        |ctx, dc| {
            let masks = [0xffu32, 0xff00, 0xff_0000].map(u32::to_le_bytes);
            info(ctx, SRC, (1, 1, 32, BI_BITFIELDS), 0, &masks);
            let hbm = section(ctx, dc, &0xffu32.to_le_bytes());
            info(ctx, INFO, (1, 1, 8, BI_RGB), 0, &[]);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, BITS_OUT, INFO, 0), 1);
            assert_eq!(out(ctx, 4), [249, 0, 0, 0]);
        },
    );
}

/// A 1-bit DIB whose table is white twice, read into 1 bit: every pixel's colour (white) maps
/// to the first nearest entry, 0 (convert_to_1 has no copy path).
#[test]
fn one_bit_maps_every_pixel_through_the_table() {
    run(
        concat!(
            module_path!(),
            "::one_bit_maps_every_pixel_through_the_table"
        ),
        |ctx, dc| {
            let white = [0xff, 0xff, 0xff, 0];
            info(ctx, SRC, (8, 1, 1, BI_RGB), 2, &[white, white]);
            let hbm = section(ctx, dc, &[0xb1, 0, 0, 0]);
            info(ctx, INFO, (8, 1, 1, BI_RGB), 0, &[]);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, BITS_OUT, INFO, 0), 1);
            assert_eq!(out(ctx, 4), [0, 0, 0, 0]);
        },
    );
}

/// A 4-bit DIB 3 pixels wide into its own table: (3 + 1) / 2 bytes copied a row, the last
/// byte's low nibble too, the rest of the row zeroed.
#[test]
fn four_bit_odd_width_copies_whole_bytes() {
    run(
        concat!(module_path!(), "::four_bit_odd_width_copies_whole_bytes"),
        |ctx, dc| {
            let table: Vec<[u8; 4]> = (0..16u8).map(|i| [0, 0, i << 4, 0]).collect();
            info(ctx, SRC, (3, 1, 4, BI_RGB), 16, &table);
            let hbm = section(ctx, dc, &[0x12, 0x3f, 0, 0]);
            info(ctx, INFO, (3, 1, 4, BI_RGB), 0, &[]);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, BITS_OUT, INFO, 0), 1);
            assert_eq!(out(ctx, 4), [0x12, 0x3f, 0, 0]);
        },
    );
}

/// An 8-bit DIB whose table is the DC's palette (black at 0 and at 100), read with
/// DIB_PAL_COLORS: the tables match, so its indices are copied (100 stays 100).
#[test]
fn pal_colors_same_table_copies_indices() {
    run(
        concat!(module_path!(), "::pal_colors_same_table_copies_indices"),
        |ctx, dc| {
            let entries: Vec<[u8; 3]> = (0..256u32)
                .map(|i| match i {
                    0 | 100 => [0, 0, 0],
                    _ => [i as u8, 1, 2],
                })
                .collect();
            select_palette(ctx, dc, &entries);
            let table: Vec<[u8; 4]> = entries.iter().map(|&[r, g, b]| [b, g, r, 0]).collect();
            info(ctx, SRC, (4, 1, 8, BI_RGB), 256, &table);
            let hbm = section(ctx, dc, &[100, 0, 5, 100]);
            info(ctx, INFO, (4, 1, 8, BI_RGB), 0, &[]);
            assert_eq!(
                GetDIBits(ctx, dc, hbm, 0, 1, BITS_OUT, INFO, DIB_PAL_COLORS),
                1
            );
            assert_eq!(out(ctx, 4), [100, 0, 5, 100]);
        },
    );
}

/// DIB_PAL_COLORS with an empty palette selected: no colour table, 0 (with bits or without),
/// the bits untouched.
#[test]
fn pal_colors_empty_palette_fails() {
    run(
        concat!(module_path!(), "::pal_colors_empty_palette_fails"),
        |ctx, dc| {
            select_palette(ctx, dc, &[]);
            let table: Vec<[u8; 4]> = (0..16u8).map(|i| [i, i, i, 0]).collect();
            info(ctx, SRC, (4, 1, 4, BI_RGB), 16, &table);
            let hbm = section(ctx, dc, &[0x12, 0x34, 0, 0]);
            for bpp in [1, 4, 8] {
                info(ctx, INFO, (4, 1, bpp, BI_RGB), 0, &[]);
                assert_eq!(
                    GetDIBits(ctx, dc, hbm, 0, 1, BITS_OUT, INFO, DIB_PAL_COLORS),
                    0
                );
                assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, 0, INFO, DIB_PAL_COLORS), 0);
            }
            assert_eq!(out(ctx, 4), [0xaa; 4]);
        },
    );
}
