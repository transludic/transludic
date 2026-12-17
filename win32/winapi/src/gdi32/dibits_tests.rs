//! GetDIBits, with expected values ported from Wine's dlls/gdi32/tests/bitmap.c:
//! test_GetDIBits_scanlines (an 8x8 bottom-up 32-bit DIB section whose pixel i is i, read into
//! bottom-up and top-down headers of heights 8, 16 and 5 from various start scanlines: the
//! returned count, the rows copied, the rows zeroed and the ones left alone) and
//! test_GetDIBits_BI_BITFIELDS (the query fills in 32 bits and BI_BITFIELDS without touching
//! the masks; a read then sets the 8-8-8 masks and biSizeImage; lines 0 with bits returns 1).
//! The ERROR_INVALID_PARAMETER for an unknown DC is read from Wine's win32u/dib.c
//! NtGdiGetDIBitsInternal.

use super::*;
use crate::{Ptr, gdi32};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const INFO: u32 = 0x3f_2000;
const DATA: u32 = 0x3f_3000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn header(ctx: &mut Context, at: u32, width: i32, height: i32, bpp: u16, compression: u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&width.to_le_bytes());
    bi.extend_from_slice(&height.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    bi.extend_from_slice(&compression.to_le_bytes());
    bi.extend_from_slice(&[0; 20]);
    bi.extend_from_slice(&[0; 12]); // bmiColors: no masks
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bi));
}

/// What a range of the output holds.
#[derive(Clone, Copy)]
enum Is {
    /// dib_bits from this index on (the section's stored, bottom-up order).
    Dib(u32),
    /// inverted_bits from this index on (the image's rows top-down).
    Inv(u32),
    Zero,
    /// Left as filled (0xaaaaaaaa).
    Kept,
}

#[test]
fn get_dibits_scanlines_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_scanlines_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx, BI, 8, 8, 32, 0);
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let dib = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!dib.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            let mut inverted = [0u32; 64];
            for i in 0..64u32 {
                ctx.memory.write::<u32>(bits + 4 * i, i);
                inverted[(56 - (i & !7) + (i & 7)) as usize] = i;
            }
            use Is::*;
            // (Wine's line, biHeight, start, lines, returned, the output's 128 DWORDs by range).
            let cases: &[(u32, i32, u32, u32, i32, &[(u32, u32, Is)])] = &[
                (4341, 8, 0, 8, 8, &[(0, 64, Dib(0))]),
                (4346, 8, 1, 5, 5, &[(0, 40, Dib(8)), (40, 64, Kept)]),
                (4352, 8, 1, 12, 7, &[(0, 56, Dib(8)), (56, 64, Kept)]),
                (4358, 8, 9, 12, 1, &[(0, 64, Kept)]),
                (
                    4365,
                    16,
                    1,
                    12,
                    5,
                    &[(0, 56, Zero), (56, 96, Dib(0)), (96, 128, Kept)],
                ),
                (
                    4373,
                    16,
                    2,
                    12,
                    6,
                    &[(0, 48, Zero), (48, 96, Dib(0)), (96, 128, Kept)],
                ),
                (4380, 16, 2, 3, 0, &[(0, 24, Zero), (24, 128, Kept)]),
                (4387, 5, 1, 2, 2, &[(0, 16, Dib(32)), (16, 128, Kept)]),
                (4396, -8, 0, 8, 8, &[(0, 64, Inv(0))]),
                (4401, -8, 1, 5, 5, &[(0, 40, Inv(16)), (40, 64, Kept)]),
                (4407, -8, 1, 12, 7, &[(0, 56, Inv(0)), (56, 64, Kept)]),
                (4413, -8, 4, 12, 4, &[(0, 32, Inv(0)), (32, 64, Kept)]),
                (4419, -8, 3, 12, 5, &[(0, 40, Inv(0)), (40, 64, Kept)]),
                (4425, -8, 3, 13, 5, &[(0, 40, Inv(0)), (40, 64, Kept)]),
                (4432, -16, 0, 16, 8, &[(0, 64, Inv(0)), (64, 128, Zero)]),
                (
                    4438,
                    -16,
                    1,
                    12,
                    5,
                    &[(0, 40, Inv(24)), (40, 96, Zero), (96, 128, Kept)],
                ),
                (
                    4445,
                    -16,
                    4,
                    12,
                    8,
                    &[(0, 64, Inv(0)), (64, 96, Zero), (96, 128, Kept)],
                ),
                (
                    4452,
                    -16,
                    5,
                    12,
                    8,
                    &[(0, 64, Inv(0)), (64, 88, Zero), (88, 128, Kept)],
                ),
                (4459, -16, 9, 12, 7, &[(0, 56, Inv(0)), (56, 128, Kept)]),
                (4465, -16, 18, 12, 1, &[(0, 128, Kept)]),
            ];
            for &(line, height, start, lines, ret, want) in cases {
                header(ctx, INFO, 8, height, 32, 0);
                // A BI_RGB header gets no masks (Wine's copy_color_info copies them only into
                // a BI_BITFIELDS one).
                ctx.memory.write::<[u32; 3]>(INFO + 40, [0x5555; 3]);
                assert!(crate::guest::fill(&mut ctx.memory, DATA, 512, 0xaa));
                assert_eq!(
                    GetDIBits(ctx, dc, dib, start, lines, DATA, INFO, 0),
                    ret,
                    "line {line}"
                );
                for &(from, to, is) in want {
                    for i in from..to {
                        let got = ctx.memory.read::<u32>(DATA + 4 * i);
                        let expect = match is {
                            Dib(o) => o + i - from,
                            Inv(o) => inverted[(o + i - from) as usize],
                            Zero => 0,
                            Kept => 0xaaaa_aaaa,
                        };
                        assert_eq!(got, expect, "line {line}: data[{i}]");
                    }
                }
                assert_eq!(ctx.memory.read::<[u32; 3]>(INFO + 40), [0x5555; 3]);
                if line == 4365 {
                    assert_eq!(ctx.memory.read::<u32>(INFO + 20), 128 * 4, "biSizeImage");
                }
            }
            // An unknown DC: 0, ERROR_INVALID_PARAMETER; a handle that isn't a bitmap: 0.
            header(ctx, INFO, 8, 8, 32, 0);
            crate::kernel32::set_last_error(0);
            assert_eq!(
                GetDIBits(ctx, HDC::from_raw(0xdead), dib, 0, 8, DATA, INFO, 0),
                0
            );
            assert_eq!(crate::kernel32::GetLastError(ctx), 87);
            assert_eq!(GetDIBits(ctx, dc, dc, 0, 8, DATA, INFO, 0), 0);
        },
    );
}

#[test]
fn get_dibits_query_then_bitfields_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_query_then_bitfields_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // A 1x1 32-bit DIB section.
            header(ctx, BI, 1, 1, 32, 0);
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!hbm.is_null());
            // The query: only biSize set.
            assert!(crate::guest::fill(&mut ctx.memory, INFO, 40 + 1024, 0));
            ctx.memory.write::<u32>(INFO, 40);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 0, 0, INFO, 0), 1);
            assert_eq!(ctx.memory.read::<u16>(INFO + 14), 32);
            assert_eq!(ctx.memory.read::<u32>(INFO + 16), 3); // BI_BITFIELDS
            assert_eq!(ctx.memory.read::<[u32; 3]>(INFO + 40), [0; 3]);
            // With bits: 1 line, the masks 8-8-8, biSizeImage set.
            ctx.memory.write::<u32>(INFO + 20, 0xdeadbeef);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0), 1);
            assert_eq!(ctx.memory.read::<u16>(INFO + 14), 32);
            assert_eq!(ctx.memory.read::<u32>(INFO + 16), 3);
            assert_eq!(
                ctx.memory.read::<[u32; 3]>(INFO + 40),
                [0xff0000, 0x00ff00, 0x0000ff]
            );
            assert_ne!(ctx.memory.read::<u32>(INFO + 20), 0xdeadbeef);
            // With bits and 0 lines (a filled-in header): 1, the masks set.
            ctx.memory.write::<[u32; 3]>(INFO + 40, [0; 3]);
            ctx.memory.write::<u32>(INFO + 20, 0xdeadbeef);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 0, DATA, INFO, 0), 1);
            assert_ne!(ctx.memory.read::<[u32; 3]>(INFO + 40), [0; 3]);
            assert_ne!(ctx.memory.read::<u32>(INFO + 20), 0xdeadbeef);
        },
    );
}

/// Rows are padded with zeros to the destination's stride (Wine: dlls/win32u/dibdrv/
/// primitives.c convert_to_888's and convert_to_8888's pad_size, the destination width or
/// stride less the pixels copied): a 1-wide 24-bit row (3 bytes, stride 4), and a header wider
/// than the bitmap.
#[test]
fn get_dibits_pads_rows_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_pads_rows_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());

            // 1x2 24 bpp, bottom-up: rows (B, G, R) 1,2,3 then 4,5,6 as stored.
            header(ctx, BI, 1, 2, 24, 0);
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory
                .write::<[u8; 8]>(bits, [1, 2, 3, 0x77, 4, 5, 6, 0x77]);
            header(ctx, INFO, 1, 2, 24, 0);
            assert!(crate::guest::fill(&mut ctx.memory, DATA, 16, 0xaa));
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 2, DATA, INFO, 0), 2);
            assert_eq!(
                ctx.memory.read::<[u8; 9]>(DATA),
                [1, 2, 3, 0, 4, 5, 6, 0, 0xaa]
            );

            // 2x1 32 bpp read into a 3-wide header: the third pixel zeroed.
            header(ctx, BI, 2, 1, 32, 0);
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory.write::<[u32; 2]>(bits, [0x11, 0x22]);
            header(ctx, INFO, 3, 1, 32, 0);
            assert!(crate::guest::fill(&mut ctx.memory, DATA, 16, 0xaa));
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0), 1);
            assert_eq!(
                ctx.memory.read::<[u32; 4]>(DATA),
                [0x11, 0x22, 0, 0xaaaa_aaaa]
            );
        },
    );
}

/// Our refusals, where Windows and Wine fault: a header far wider than memory is 0 with
/// ERROR_NOACCESS and nothing written (the whole destination is checked first, even for a row
/// of the bitmap's own); a bitmap whose bits aren't in guest memory is 0 (faked), nothing
/// written.
#[test]
fn get_dibits_refusals_ours() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_refusals_ours"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            header(ctx, BI, 2, 1, 32, 0);
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            for height in [16, 1] {
                header(ctx, INFO, i32::MAX, height, 32, 0);
                assert!(crate::guest::fill(&mut ctx.memory, DATA, 16, 0xaa));
                crate::kernel32::set_last_error(0);
                assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0), 0);
                assert_eq!(crate::kernel32::GetLastError(ctx), 998);
                assert_eq!(ctx.memory.read::<[u8; 16]>(DATA), [0xaa; 16]);
            }
            // A bitmap whose last rows run past the guest memory: nothing written.
            let end = ctx.memory.bytes.len() as u32;
            let (bad, _) = gdi32::lock()
                .new_bitmap_handle(crate::bitmap_format::Bitmap::new_simple(4, 4, end - 40));
            header(ctx, INFO, 4, -4, 32, 0);
            assert!(crate::guest::fill(&mut ctx.memory, DATA, 64, 0xaa));
            assert_eq!(GetDIBits(ctx, dc, bad, 0, 4, DATA, INFO, 0), 0);
            assert_eq!(ctx.memory.read::<[u8; 64]>(DATA), [0xaa; 64]);
        },
    );
}

/// A 32-bit BI_BITFIELDS section in another layout (red 0xff, green 0xff00, blue 0xff0000) read
/// into 24 bits: each channel through its mask (Wine's dibdrv/primitives.c convert_to_888 from
/// a 32-bit source with masks: get_field), so pixel 0x00123456 is red 0x56, green 0x34, blue
/// 0x12, stored B, G, R.
#[test]
fn get_dibits_bitfields_section_converts_as_wine() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::get_dibits_bitfields_section_converts_as_wine"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx, BI, 1, 1, 32, 3);
            ctx.memory
                .write::<[u32; 3]>(BI + 40, [0x0000ff, 0x00ff00, 0xff0000]);
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory.write::<u32>(bits, 0x0012_3456);
            header(ctx, INFO, 1, 1, 24, 0);
            assert!(crate::guest::fill(&mut ctx.memory, DATA, 8, 0xaa));
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0), 1);
            assert_eq!(ctx.memory.read::<[u8; 4]>(DATA), [0x12, 0x34, 0x56, 0]);
        },
    );
}

/// A 32-bit BI_BITFIELDS DIB section keeps its own masks (red 0xff, green 0xff00, blue
/// 0xff0000): ported from Wine's tests/bitmap.c test_GetDIBits_BI_BITFIELDS (the query leaves
/// the masks alone; a read returns the section's masks and sets biSizeImage). Its pixel comes
/// back as stored (Wine's convert_to_8888 copies a source of the same format).
#[test]
fn get_dibits_bitfields_section_masks_as_wine() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::get_dibits_bitfields_section_masks_as_wine"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx, BI, 1, 1, 32, 3);
            ctx.memory
                .write::<[u32; 3]>(BI + 40, [0x0000ff, 0x00ff00, 0xff0000]);
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!hbm.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory.write::<u32>(bits, 0x0012_3456);

            assert!(crate::guest::fill(&mut ctx.memory, INFO, 40 + 1024, 0));
            ctx.memory.write::<u32>(INFO, 40);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 0, 0, INFO, 0), 1);
            assert_eq!(ctx.memory.read::<u32>(INFO + 16), 3);
            assert_eq!(ctx.memory.read::<[u32; 3]>(INFO + 40), [0; 3]);

            ctx.memory.write::<u32>(INFO + 20, 0xdeadbeef);
            assert_eq!(GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0), 1);
            assert_eq!(
                ctx.memory.read::<[u32; 3]>(INFO + 40),
                [0x0000ff, 0x00ff00, 0xff0000]
            );
            assert_ne!(ctx.memory.read::<u32>(INFO + 20), 0xdeadbeef);
            assert_eq!(ctx.memory.read::<u32>(DATA), 0x0012_3456);
        },
    );
}

/// 32-bit BI_BITFIELDS sections with fields wider and narrower than 8 bits read into 24 bits:
/// Wine's dibdrv/primitives.c get_field (shift by shift - (8 - len), keep field_masks[len], repeat
/// the top bits). 10-10-10 (red 0x3ff00000, green 0xffc00, blue 0x3ff): red 0x200 -> 0x80, green
/// 0x3ff -> 0xff, blue 0x001 -> 0x00. 5-6-5 (0xf800, 0x7e0, 0x1f): red 0x10 -> 0x84, green 0x20
/// -> 0x82, blue 0x01 -> 0x08.
#[test]
fn get_dibits_bitfields_wide_and_narrow_fields_as_wine() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::get_dibits_bitfields_wide_and_narrow_fields_as_wine"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            for (masks, pixel, bgr) in [
                (
                    [0x3ff0_0000u32, 0x000f_fc00, 0x0000_03ff],
                    (0x200u32 << 20) | (0x3ff << 10) | 0x001,
                    [0x00u8, 0xff, 0x80],
                ),
                (
                    [0xf800, 0x07e0, 0x001f],
                    (0x10 << 11) | (0x20 << 5) | 0x01,
                    [0x08, 0x82, 0x84],
                ),
            ] {
                header(ctx, BI, 1, 1, 32, 3);
                ctx.memory.write::<[u32; 3]>(BI + 40, masks);
                let hbm =
                    gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
                let bits = ctx.memory.read::<u32>(BITS_OUT);
                ctx.memory.write::<u32>(bits, pixel);
                header(ctx, INFO, 1, 1, 24, 0);
                assert!(crate::guest::fill(&mut ctx.memory, DATA, 8, 0xaa));
                assert_eq!(
                    GetDIBits(ctx, dc, hbm, 0, 1, DATA, INFO, 0),
                    1,
                    "{masks:x?}"
                );
                assert_eq!(ctx.memory.read::<[u8; 3]>(DATA), bgr, "{masks:x?}");
            }
        },
    );
}

/// Windows' 20 static colours (DEFAULT_PALETTE), red, green, blue: what Wine's
/// test_GetDIBits reads with GetPaletteEntries(GetStockObject(DEFAULT_PALETTE)).
const DEFAULT_PAL: [[u8; 3]; 20] = [
    [0, 0, 0],
    [0x80, 0, 0],
    [0, 0x80, 0],
    [0x80, 0x80, 0],
    [0, 0, 0x80],
    [0x80, 0, 0x80],
    [0, 0x80, 0x80],
    [0xc0, 0xc0, 0xc0],
    [0xc0, 0xdc, 0xc0],
    [0xa6, 0xca, 0xf0],
    [0xff, 0xfb, 0xf0],
    [0xa0, 0xa0, 0xa4],
    [0x80, 0x80, 0x80],
    [0xff, 0, 0],
    [0, 0xff, 0],
    [0xff, 0xff, 0],
    [0, 0, 0xff],
    [0xff, 0, 0xff],
    [0, 0xff, 0xff],
    [0xff, 0xff, 0xff],
];

/// The RGBQUAD (blue, green, red, 0) of `c`.
fn quad([r, g, b]: [u8; 3]) -> [u8; 4] {
    [b, g, r, 0]
}

/// Wine's test_GetDIBits (dlls/gdi32/tests/bitmap.c 2100-2390): a 16x16 image whose rows are
/// white and black in turn (row 0 white), as a 1-bit device bitmap and as a device-depth one,
/// read into bottom-up 1-, 4- and 8-bit DIBs with biClrUsed 37:
/// - every read returns 16 lines and leaves biClrUsed 0;
/// - 1 bit: black and white in the colour table, the rest of bmiColors untouched, the bits
///   dib_bits_1 (bottom-up: the first row black); with DIB_PAL_COLORS and no bits the table is
///   the WORDs 0 and 1 (2194/2300);
/// - 4 bits: the default palette's entries 0-7 then 12-19, 7 and 12 swapped (2338);
/// - 8 bits: its entries 0-9, then (i & 7) << 5, (i & 0x38) << 2, i & 0xc0, then 10-19 (2383).
/// The 4- and 8-bit pixels (black 0, white 15 / 255) are the nearest table entries (Wine:
/// dibdrv/primitives.c convert_to_4/8, rgb_to_pixel_colortable).
#[test]
fn get_dibits_palette_formats_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_palette_formats_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            // bmp_bits_1 (2-byte rows), then a device-depth copy.
            let rows1: Vec<u8> = (0..16)
                .flat_map(|y| [if y % 2 == 0 { 0xff } else { 0 }; 2])
                .collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, DATA, &rows1));
            let mono = gdi32::CreateBitmap(ctx, 16, 16, 1, 1, DATA);
            let deep = gdi32::CreateCompatibleBitmap(ctx, dc, 16, 16);
            let rows32: Vec<u8> = (0..16)
                .flat_map(|y| [if y % 2 == 0 { 0xff } else { 0 }; 64])
                .collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, DATA, &rows32));
            assert_eq!(gdi32::SetBitmapBits(ctx, deep, 1024, DATA), 1024);
            let colors = INFO + 40;
            let mut dib_bits_1 = Vec::new();
            for y in 0..16 {
                dib_bits_1.extend_from_slice(&if y % 2 == 0 {
                    [0; 4]
                } else {
                    [0xff, 0xff, 0, 0]
                });
            }
            let table4: Vec<[u8; 3]> = (0..16)
                .map(|i| {
                    let e = match if i < 8 { i } else { i + 4 } {
                        7 => 12,
                        12 => 7,
                        e => e,
                    };
                    DEFAULT_PAL[e]
                })
                .collect();
            let table8: Vec<[u8; 3]> = (0..256usize)
                .map(|i| match i {
                    0..10 => DEFAULT_PAL[i],
                    246.. => DEFAULT_PAL[i - 236],
                    _ => {
                        let i = i as u8;
                        [(i & 7) << 5, (i & 0x38) << 2, i & 0xc0]
                    }
                })
                .collect();
            let set_used = |ctx: &mut Context| {
                assert!(crate::guest::write_bytes(
                    &mut ctx.memory,
                    INFO + 32,
                    &37u32.to_le_bytes()
                ));
            };
            for hbm in [mono, deep] {
                // 1 bit.
                header(ctx, INFO, 16, 16, 1, 0);
                set_used(ctx);
                assert!(crate::guest::fill(&mut ctx.memory, colors, 1024, 0xaa));
                assert!(crate::guest::fill(&mut ctx.memory, BITS_OUT, 1024, 0xaa));
                assert_eq!(GetDIBits(ctx, dc, hbm, 0, 16, BITS_OUT, INFO, 0), 16);
                assert_eq!(ctx.memory.read::<u32>(INFO + 32), 0);
                assert_eq!(ctx.memory.read::<u32>(INFO + 20), 64);
                assert_eq!(
                    ctx.memory.read::<[u8; 8]>(colors),
                    [0, 0, 0, 0, 0xff, 0xff, 0xff, 0]
                );
                assert_eq!(ctx.memory.read::<[u8; 8]>(colors + 8), [0xaa; 8]);
                assert_eq!(
                    crate::guest::bytes(&ctx.memory, BITS_OUT, 64).unwrap(),
                    &dib_bits_1[..]
                );
                // Its palette indices: no bits.
                assert!(crate::guest::fill(&mut ctx.memory, colors, 1024, 0xaa));
                GetDIBits(ctx, dc, hbm, 0, 0, 0, INFO, DIB_PAL_COLORS);
                assert_eq!(ctx.memory.read::<[u16; 3]>(colors), [0, 1, 0xaaaa]);
                // 4 bits.
                header(ctx, INFO, 16, 16, 4, 0);
                set_used(ctx);
                assert!(crate::guest::fill(&mut ctx.memory, colors, 1024, 0xaa));
                assert_eq!(GetDIBits(ctx, dc, hbm, 0, 16, BITS_OUT, INFO, 0), 16);
                assert_eq!(ctx.memory.read::<u32>(INFO + 32), 0);
                let got: Vec<u8> = crate::guest::bytes(&ctx.memory, colors, 64)
                    .unwrap()
                    .to_vec();
                let want: Vec<u8> = table4.iter().flat_map(|&c| quad(c)).collect();
                assert_eq!(got, want);
                assert_eq!(
                    crate::guest::bytes(&ctx.memory, BITS_OUT, 16).unwrap(),
                    &[[0u8; 8], [0xff; 8]].concat()[..]
                );
                // 8 bits.
                header(ctx, INFO, 16, 16, 8, 0);
                set_used(ctx);
                assert!(crate::guest::fill(&mut ctx.memory, colors, 1024, 0xaa));
                assert_eq!(GetDIBits(ctx, dc, hbm, 0, 16, BITS_OUT, INFO, 0), 16);
                assert_eq!(ctx.memory.read::<u32>(INFO + 32), 0);
                let got: Vec<u8> = crate::guest::bytes(&ctx.memory, colors, 1024)
                    .unwrap()
                    .to_vec();
                let want: Vec<u8> = table8.iter().flat_map(|&c| quad(c)).collect();
                assert_eq!(got, want);
                assert_eq!(
                    crate::guest::bytes(&ctx.memory, BITS_OUT, 32).unwrap(),
                    &[[0u8; 16], [0xff; 16]].concat()[..]
                );
            }
        },
    );
}
