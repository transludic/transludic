// SPDX-License-Identifier: Apache-2.0
//! BitBlt into a 4-bit DIB section, into an 8-bit one whose colour table is gone, and into a
//! 32-bit one with a table; TransparentBlt into an 8-bit one, from another DC and from its own.
//! Expected values follow from the formats (a 4-bit row holds two pixels a byte, the left one
//! in the high half) and from the source being read before the destination is written.
// provenance: clean (no outside source; the 8-bit default table is this project's choice)

use std::sync::Arc;

use runtime::Context;

use crate::{
    Ptr,
    bitmap_format::Bitmap,
    gdi32::{self, HDC, HGDIOBJ, Object},
};

const INFO: u32 = 0x3f_0000;
const SOURCE: u32 = 0x3f_0800;
const BITS_OUT: u32 = 0x3f_1000;
const SRCCOPY: u32 = 0x00cc_0020;

/// 0x00RRGGBB: red, green, blue, white.
const FOUR: [u32; 4] = [0xff_0000, 0x00_ff00, 0x00_00ff, 0xff_ffff];

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx.cpu.regs.esp = 0x3e_0000;
    ctx
}

/// A DC with a new 4 x 1 DIB section of `bpp` bits selected, and where its bits are.
fn section(ctx: &mut Context, at: u32, bpp: u32, table: &[u32]) -> (HDC, HGDIOBJ, u32) {
    let mut words = vec![40, 4, -1i32 as u32, bpp << 16 | 1, 0, 0, 0, 0, 0, 0];
    if bpp <= 8 {
        words.extend(table);
        words.resize(10 + (1 << bpp), 0);
    }
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(at), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, bmp, ctx.memory.read::<u32>(BITS_OUT))
}

fn source(ctx: &mut Context) -> HDC {
    let (dc, _, bits) = section(ctx, SOURCE, 32, &[]);
    for (at, v) in (bits..).step_by(4).zip(FOUR) {
        ctx.memory.write::<u32>(at, v);
    }
    dc
}

/// Replaces the colour table of the DIB section `bmp`, selected into `dc`.
fn set_table(dc: HDC, bmp: HGDIOBJ, table: Box<[gdi32::COLORREF]>) {
    let mut state = gdi32::lock();
    let Some(Object::Bitmap(old)) = state.objects.get(bmp) else {
        panic!("not a bitmap");
    };
    let new = Arc::new(Bitmap {
        width: old.width,
        height: old.height,
        is_bottom_up: old.is_bottom_up,
        bit_count: old.bit_count,
        palette: table,
        pixels: old.pixels,
        bgrx: old.bgrx,
        masks: old.masks,
        bitfields: old.bitfields,
        dib: old.dib,
        foreign_bits: old.foreign_bits,
        pitch: old.pitch,
    });
    state.dcs.get_mut(dc).expect("the DC").bitmap = (bmp, new);
}

#[test]
fn bitblt_into_four_bits_puts_the_left_pixel_in_the_high_half() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::bitblt_into_four_bits_puts_the_left_pixel_in_the_high_half"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let from = source(ctx);
            // Entry 0 black, then FOUR: red is 1, green 2, blue 3, white 4.
            let table = [0, FOUR[0], FOUR[1], FOUR[2], FOUR[3]];
            let (dc, _, bits) = section(ctx, INFO, 4, &table);
            assert!(gdi32::BitBlt(ctx, dc, 0, 0, 4, 1, from, 0, 0, SRCCOPY));
            assert_eq!(ctx.memory.read::<[u8; 2]>(bits), [0x12, 0x34]);
        },
    );
}

#[test]
fn bitblt_into_eight_bits_without_a_table_uses_the_default_one() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::bitblt_into_eight_bits_without_a_table_uses_the_default_one"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let from = source(ctx);
            let (dc, bmp, bits) = section(ctx, INFO, 8, &[]);
            set_table(dc, bmp, Box::new([]));
            assert!(gdi32::BitBlt(ctx, dc, 0, 0, 4, 1, from, 0, 0, SRCCOPY));
            let defaults = super::super::palette::default_color_table(8);
            let got = ctx.memory.read::<[u8; 4]>(bits);
            for (index, want) in got.into_iter().zip(FOUR) {
                let [r, g, b] = defaults[usize::from(index)].to_rgb();
                assert_eq!(u32::from_be_bytes([0, r, g, b]), want);
            }
        },
    );
}

#[test]
fn bitblt_into_thirty_two_bits_with_a_table_draws() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::bitblt_into_thirty_two_bits_with_a_table_draws"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let from = source(ctx);
            let (dc, bmp, bits) = section(ctx, INFO, 32, &[]);
            set_table(dc, bmp, Box::new([gdi32::COLORREF(0)]));
            assert!(gdi32::BitBlt(ctx, dc, 0, 0, 4, 1, from, 0, 0, SRCCOPY));
            assert_eq!(ctx.memory.read::<[u32; 4]>(bits), FOUR);
        },
    );
}

/// A DC with a new 5 x 3 top-down 8-bit DIB section selected (its rows 8 bytes, 3 of them
/// padding), and where its bits are. Entries 1 and 5 are both red.
fn eight_bits(ctx: &mut Context) -> (HDC, u32) {
    let mut words = vec![40, 5, -3i32 as u32, 8 << 16 | 1, 0, 0, 0, 0, 0, 0];
    words.extend([0, FOUR[0], FOUR[1], FOUR[2], FOUR[3], FOUR[0]]);
    words.resize(10 + 256, 0);
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, INFO, &bytes));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(INFO), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, ctx.memory.read::<u32>(BITS_OUT))
}

#[test]
fn transparent_blt_into_eight_bits_changes_no_byte_outside_its_rectangle() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::transparent_blt_into_eight_bits_changes_no_byte_outside_its_rectangle"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let from = source(ctx);
            let (dc, bits) = eight_bits(ctx);
            // The higher of the two red entries everywhere, and a mark in the padding.
            let mut want = [[5u8, 5, 5, 5, 5, 0xee, 0xee, 0xee]; 3];
            ctx.memory.write(bits, want);
            // Red, green (the key), blue into (1, 1)..(4, 2).
            assert!(crate::msimg32::TransparentBlt(
                ctx, dc, 1, 1, 3, 1, from, 0, 0, 3, 1, 0x00ff00
            ));
            want[1][1] = 1;
            want[1][3] = 3;
            assert_eq!(ctx.memory.read::<[[u8; 8]; 3]>(bits), want);
        },
    );
}

#[test]
fn transparent_blt_within_one_dc_reads_before_it_writes() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::transparent_blt_within_one_dc_reads_before_it_writes"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, bits) = eight_bits(ctx);
            ctx.memory.write(bits, [[1u8; 8], [2u8; 8], [3u8; 8]]);
            // Rows 0 and 1 go one row down; no pixel has the key, white.
            assert!(crate::msimg32::TransparentBlt(
                ctx,
                dc,
                0,
                1,
                5,
                2,
                dc,
                0,
                0,
                5,
                2,
                0x00ff_ffff
            ));
            let got = ctx.memory.read::<[[u8; 8]; 3]>(bits);
            assert_eq!(got[1][..5], [1; 5]);
            assert_eq!(got[2][..5], [2; 5]);
        },
    );
}
