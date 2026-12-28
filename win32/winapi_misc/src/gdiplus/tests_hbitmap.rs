// provenance: clean Microsoft's BITMAPINFOHEADER page, Wine's dlls/gdiplus/tests/image.c, test_GdipCreateBitmapFromHBITMAP
//! A bitmap from a DIB section of each depth below 32 bits (32 is a row of gdip22.c): its pixel
//! format, and its pixels as the DIB's bytes and colour table define them.
//! <https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-bitmapinfoheader>

use super::OK;
use super::format;
use super::tests_pictures::{row, widths};
use super::tests_replay::Probe;
use crate::gdi32::{self, HDC};
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const NUM: u32 = 0x40_0030;
const BI: u32 = 0x40_5000;
const PPV: u32 = 0x40_6000;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// RGBQUADs: blue in the low byte.
const TABLE: [u32; 4] = [0x0010_2030, 0x0040_5060, 0x0070_8090, 0x00a0_b0c0];

struct Dib {
    bits: u32,
    compression: u32,
    /// What follows the header: the colour table or the masks.
    after: &'static [u32],
    /// Two rows of four pixels, top first, as the little-endian words of the DIB.
    words: &'static [u32],
    format: u32,
    /// The two rows as ARGB.
    rows: [[u32; 4]; 2],
}

fn same(dib: &Dib) {
    for &wide in widths() {
        let mut p = Probe::new(wide);
        let compression = dib.compression;
        assert!(super::hbitmap::write_header(
            &mut p.ctx,
            BI,
            (4, 2),
            dib.bits,
            compression
        ));
        for (i, &v) in (0u32..).zip(dib.after) {
            p.w32(BI + 40 + 4 * i, v);
        }
        let dc = gdi32::CreateCompatibleDC(&mut p.ctx, HDC::null());
        let hb = gdi32::CreateDIBSection(
            &mut p.ctx,
            dc,
            crate::Ptr::new(BI),
            0,
            crate::Ptr::new(PPV),
            0,
            0,
        );
        assert!(!hb.is_null());
        let pixels = p.r32(PPV);
        for (i, &v) in (0u32..).zip(dib.words) {
            p.w32(pixels + 4 * i, v);
        }
        p.preset(OUT);
        assert_eq!(p.from_hbitmap(u64::from(hb.to_raw()), OUT), OK);
        let image = p.handle(OUT);
        assert_eq!(p.pixel_format(image, NUM), OK);
        assert_eq!(p.r32(NUM), dib.format, "64-bit caller {wide}");
        for (y, want) in (0u32..).zip(dib.rows) {
            assert_eq!(
                row(&mut p, image, 4, y),
                want,
                "row {y}, 64-bit caller {wide}"
            );
        }
        assert_eq!(p.dispose(image), OK);
    }
}

#[test]
fn from_a_1_bit_bitmap() {
    in_own_process(concat!(module_path!(), "::from_a_1_bit_bitmap"), || {
        let (a, b) = (0xff10_2030, 0xff40_5060);
        same(&Dib {
            bits: 1,
            compression: BI_RGB,
            after: &[0x0010_2030, 0x0040_5060],
            // Indices 0101 and 1010, the first pixel in the highest bit.
            words: &[0x50, 0xa0],
            format: format::INDEXED_1,
            rows: [[a, b, a, b], [b, a, b, a]],
        });
    });
}

/// (Wine's test has no 4-bit case: 4bppIndexed is the format of that depth.)
#[test]
fn from_a_4_bit_bitmap() {
    in_own_process(concat!(module_path!(), "::from_a_4_bit_bitmap"), || {
        let [a, b, c, d] = TABLE.map(|v| v | 0xff00_0000);
        same(&Dib {
            bits: 4,
            compression: BI_RGB,
            after: &TABLE,
            // Indices 0123 and 3210, the first pixel in the high half of a byte.
            words: &[0x2301, 0x1032],
            format: format::INDEXED_4,
            rows: [[a, b, c, d], [d, c, b, a]],
        });
    });
}

#[test]
fn from_an_8_bit_bitmap() {
    in_own_process(concat!(module_path!(), "::from_an_8_bit_bitmap"), || {
        let [a, b, c, d] = TABLE.map(|v| v | 0xff00_0000);
        same(&Dib {
            bits: 8,
            compression: BI_RGB,
            after: &TABLE,
            words: &[0x0302_0100, 0x0001_0203],
            format: format::INDEXED_8,
            rows: [[a, b, c, d], [d, c, b, a]],
        });
    });
}

/// Red, green, blue and white, of 5 bits each and of 5, 6 and 5.
#[test]
fn from_16_bit_bitmaps() {
    in_own_process(concat!(module_path!(), "::from_16_bit_bitmaps"), || {
        let colours = [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ffff];
        let mut backwards = colours;
        backwards.reverse();
        same(&Dib {
            bits: 16,
            compression: BI_RGB,
            after: &[],
            words: &[0x03e0_7c00, 0x7fff_001f, 0x001f_7fff, 0x7c00_03e0],
            format: format::RGB_555,
            rows: [colours, backwards],
        });
        same(&Dib {
            bits: 16,
            compression: BI_BITFIELDS,
            after: &[0xf800, 0x07e0, 0x001f],
            words: &[0x07e0_f800, 0xffff_001f, 0x001f_ffff, 0xf800_07e0],
            format: format::RGB_565,
            rows: [colours, backwards],
        });
    });
}

#[test]
fn from_a_24_bit_bitmap() {
    in_own_process(concat!(module_path!(), "::from_a_24_bit_bitmap"), || {
        same(&Dib {
            bits: 24,
            compression: BI_RGB,
            after: &[],
            // Blue, green, red for each pixel: the bytes 1 to 12, then 13 to 24.
            words: &[
                0x0403_0201,
                0x0807_0605,
                0x0c0b_0a09,
                0x100f_0e0d,
                0x1413_1211,
                0x1817_1615,
            ],
            format: format::RGB_24,
            rows: [
                [0xff03_0201, 0xff06_0504, 0xff09_0807, 0xff0c_0b0a],
                [0xff0f_0e0d, 0xff12_1110, 0xff15_1413, 0xff18_1716],
            ],
        });
    });
}
