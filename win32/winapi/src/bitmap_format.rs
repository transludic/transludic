//! The bitmap file/memory format and pixel buffers.

use zerocopy::FromBytes;

use crate::{FromABIParam, gdi32::COLORREF};

#[derive(Debug, Eq, PartialEq, win32_derive::ABIEnum)]
pub enum BI {
    RGB = 0,
    RLE8 = 1,
    RLE4 = 2,
    BITFIELDS = 3,
    JPEG = 4,
    PNG = 5,
}

#[repr(C)]
#[derive(Debug, Clone)]
pub struct BITMAPFILEHEADER {
    pub bfType: u16,
    pub bfSize: u32,
    pub bfReserved1: u16,
    pub bfReserved2: u16,
    pub bfOffBits: u32,
}

#[repr(C)]
#[derive(Debug, Clone, zerocopy::FromBytes)]
pub struct BITMAPCOREHEADER {
    pub bcSize: u32,
    pub bcWidth: u16,
    pub bcHeight: u16,
    pub bcPlanes: u16,
    pub bcBitCount: u16,
}
impl BITMAPCOREHEADER {
    pub fn stride(&self) -> usize {
        // Bitmap row stride is padded out to 4 bytes per row.
        ((((self.bcWidth * self.bcBitCount) as usize) + 31) & !31) >> 3
    }
}

#[repr(C)]
#[derive(Debug, Clone, zerocopy::FromBytes)]
pub struct BITMAPINFOHEADER {
    pub biSize: u32,
    pub biWidth: u32,
    pub biHeight: u32,
    pub biPlanes: u16,
    pub biBitCount: u16,
    pub biCompression: u32,
    pub biSizeImage: u32,
    pub biXPelsPerMeter: u32,
    pub biYPelsPerMeter: u32,
    pub biClrUsed: u32,
    pub biClrImportant: u32,
}

impl BITMAPINFOHEADER {
    pub fn width(&self) -> u32 {
        self.biWidth
    }

    pub fn stride(&self) -> usize {
        // Bitmap row stride is padded out to 4 bytes per row.
        (((self.biWidth as usize * self.biBitCount as usize) + 31) & !31) >> 3
    }

    pub fn height(&self) -> u32 {
        // Height is negative if top-down DIB.
        (self.biHeight as i32).abs() as u32
    }

    pub fn is_bottom_up(&self) -> bool {
        (self.biHeight as i32) > 0
    }

    pub fn compression(&self) -> BI {
        BI::from_abi(self.biCompression)
    }
}

pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub is_bottom_up: bool,
    pub bit_count: u8,
    pub palette: Box<[COLORREF]>,
    pub pixels: u32,
    /// 32-bit pixels in Windows' B,G,R,X order (bitmaps the app describes), rather than the
    /// RGBA that our own surfaces use.
    pub bgrx: bool,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Bitmap {{ {w}x{h} {bpp}bpp bottom_up:{is_bottom_up} palette:{entries} pixels:{pixels:0x} }}",
            w = self.width,
            h = self.height,
            bpp = self.bit_count,
            is_bottom_up = self.is_bottom_up,
            entries = self.palette.len(),
            pixels = self.pixels,
        )
    }
}

impl Bitmap {
    /// A "simple" bitmap is RGBA top-down.
    pub fn new_simple(width: u32, height: u32, pixels: u32) -> Self {
        Self {
            width,
            height,
            is_bottom_up: false,
            bit_count: 32,
            palette: Box::new([]),
            pixels,
            bgrx: false,
        }
    }

    pub fn is_simple(&self) -> bool {
        self.is_bottom_up == false && self.bit_count == 32 && self.palette.len() == 0
    }

    pub fn stride(&self) -> u32 {
        // Bitmap row stride is padded out to 4 bytes per row.
        (((self.width * self.bit_count as u32) + 31) & !31) / 8
    }

    pub fn pixels_len(&self) -> usize {
        (self.height * self.stride()) as usize
    }

    pub fn pixels_range(&self) -> std::ops::Range<usize> {
        self.pixels as usize..self.pixels as usize + self.pixels_len()
    }

    pub fn pixels_mut<'a>(&self, memory: &'a mut runtime::Memory) -> &'a mut [u8] {
        &mut memory.bytes[self.pixels_range()]
    }

    // TODO: when parsing a bitmap from memory it's unclear how much memory we'll need
    // to read until we've read the bitmap header.  This means the caller cannot know how
    // big of a slice to provide.
    pub fn parse(buf: &[u8]) -> (Self, &[u8]) {
        use zerocopy::FromBytes;
        let (header_size, _) = <u32>::read_from_prefix(buf).unwrap();
        match header_size {
            12 => {
                let (header, rest) = BITMAPCOREHEADER::read_from_prefix(buf).unwrap();
                Self::parseBMPv2(&header, rest)
            }
            40 => {
                let (header, rest) = BITMAPINFOHEADER::read_from_prefix(buf).unwrap();
                // BI_BITFIELDS (3): three color masks follow a BITMAPINFOHEADER. Only the
                // standard layouts (565 / 888) are expected, so the masks are skipped.
                let rest = if header.biCompression == 3 {
                    &rest[12..]
                } else {
                    rest
                };
                Self::parseBMPv3(&header, rest)
            }
            // BITMAPV4HEADER (108) / BITMAPV5HEADER (124): a BITMAPINFOHEADER followed by
            // color masks and colorspace/gamma fields. We read the core and skip the extras,
            // the masks included (they are part of these headers); the palette (if any) and
            // pixels follow the full header.
            108 | 124 => {
                let (header, _) = BITMAPINFOHEADER::read_from_prefix(buf).unwrap();
                let rest = &buf[header_size as usize..];
                Self::parseBMPv3(&header, rest)
            }
            _ => unimplemented!("unimplemented bitmap header size {}", header_size),
        }
    }

    /// buf is the bytes following the header.
    fn parseBMPv2<'a>(header: &BITMAPCOREHEADER, buf: &'a [u8]) -> (Self, &'a [u8]) {
        let palette_len = if header.bcBitCount <= 8 {
            2usize.pow(header.bcBitCount as u32)
        } else {
            todo!();
        };
        let (palette, buf) = <[[u8; 3]]>::ref_from_prefix_with_elems(buf, palette_len).unwrap(); // RGBTRIPLE
        let palette = palette
            .into_iter()
            .map(|&[b, g, r]| COLORREF::from_rgb(r, g, b))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let pixels = &buf[..(header.bcHeight as usize * header.stride())];
        let bitmap = Bitmap {
            width: header.bcWidth as u32,
            height: header.bcHeight as u32,
            is_bottom_up: true, // MSDN: "BITMAPCOREHEADER bitmaps cannot be top-down bitmaps"
            bit_count: header.bcBitCount as u8,
            palette,
            pixels: 0,
            bgrx: true,
        };
        (bitmap, pixels)
    }

    /// buf is the bytes following the header and, for BI_BITFIELDS, its color masks.
    fn parseBMPv3<'a>(header: &BITMAPINFOHEADER, buf: &'a [u8]) -> (Self, &'a [u8]) {
        match header.biCompression {
            c if c == BI::RGB as u32 => {}
            3 => {} // BI_BITFIELDS: the caller skipped the masks
            c => todo!("compression {c:?}"),
        }
        let palette_len = if header.biClrUsed > 0 {
            header.biClrUsed as usize
        } else if header.biBitCount <= 8 {
            2usize.pow(header.biBitCount as u32)
        } else {
            0 // true color
        };

        let (palette, buf) = <[[u8; 4]]>::ref_from_prefix_with_elems(buf, palette_len).unwrap(); // RGBQUAD
        let palette = palette
            .into_iter()
            .map(|&[b, g, r, _]| COLORREF::from_rgb(r, g, b))
            .collect::<Vec<_>>()
            .into_boxed_slice();

        let pixels = &buf[..(header.height() as usize * header.stride())];
        let bitmap = Bitmap {
            width: header.biWidth,
            height: header.height(),
            is_bottom_up: header.is_bottom_up(),
            bit_count: header.biBitCount as u8,
            palette,
            pixels: 0,
            bgrx: true,
        };
        (bitmap, pixels)
    }

    pub fn read_pixels(&self, pixels: &[u8], y: u32, x1: u32, x2: u32, dst: &mut [u8]) {
        match self.bit_count {
            32 => {
                let len = ((x2 - x1) * 4) as usize;
                let src = &pixels[(y * self.stride() + x1 * 4) as usize..][..len];
                if self.bgrx {
                    for (d, s) in dst[..len].chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                        d.copy_from_slice(&[s[2], s[1], s[0], 0xff]);
                    }
                } else {
                    dst[..len].copy_from_slice(src);
                }
            }
            8 => {
                let src = &pixels[(y * self.stride()) as usize..];
                for (srci, dsti) in (x1..x2).zip((0..).step_by(4)) {
                    let color = self.palette[src[srci as usize] as usize];
                    dst[dsti..][..4].copy_from_slice(&color.to_pixel());
                }
            }
            4 => {
                let src = &pixels[(y * self.stride()) as usize..];
                for (srci, dsti) in (x1..x2).zip((0..).step_by(4)) {
                    let color = self.palette[if srci % 2 == 0 {
                        src[(srci / 2) as usize] >> 4
                    } else {
                        src[(srci / 2) as usize] & 0xf
                    } as usize];
                    dst[dsti..][..4].copy_from_slice(&color.to_pixel());
                }
            }
            _ => todo!("{}", self.bit_count),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 32-bpp BITMAPV5HEADER with BI_BITFIELDS: its masks are part of the 124-byte header, so
    /// the pixels start right after it (not 12 bytes, i.e. 3 pixels, later).
    #[test]
    fn v5_bitfields_32bpp_pixels_follow_header() {
        let (w, h) = (2u32, 2u32);
        let mut buf = Vec::new();
        buf.extend_from_slice(&124u32.to_le_bytes()); // bV5Size
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // planes
        buf.extend_from_slice(&32u16.to_le_bytes()); // bit count
        buf.extend_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        buf.extend_from_slice(&[0; 20]); // size image, ppm x/y, clr used, clr important
        for mask in [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0xff00_0000] {
            buf.extend_from_slice(&mask.to_le_bytes());
        }
        buf.resize(124, 0); // cstype, endpoints, gamma, intent, profile
        let pixels: Vec<u8> = (0..w * h * 4).map(|i| i as u8 + 1).collect();
        buf.extend_from_slice(&pixels);

        let (bitmap, px) = Bitmap::parse(&buf);
        assert_eq!((bitmap.width, bitmap.height, bitmap.bit_count), (2, 2, 32));
        assert!(bitmap.palette.is_empty());
        assert_eq!(px, &pixels[..]);
    }

    /// A BITMAPINFOHEADER with BI_BITFIELDS: the three masks follow the 40-byte header.
    #[test]
    fn v3_bitfields_16bpp_skips_masks() {
        let (w, h) = (2u32, 1u32);
        let mut buf = Vec::new();
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&[0; 20]);
        for mask in [0xf800u32, 0x07e0, 0x001f] {
            buf.extend_from_slice(&mask.to_le_bytes());
        }
        let pixels = [1u8, 2, 3, 4];
        buf.extend_from_slice(&pixels);

        let (bitmap, px) = Bitmap::parse(&buf);
        assert_eq!(bitmap.bit_count, 16);
        assert_eq!(px, &pixels[..]);
    }
}
