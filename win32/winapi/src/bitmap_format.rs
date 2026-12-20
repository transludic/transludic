// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// field follows Wine (found by the provenance review, issue 628 follow-up); the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/dibdrv/primitives.c:
//   Copyright 2011 Huw Davies
// Wine 12.0-rc1 dlls/win32u/dibdrv/dc.c:
//   Copyright 2011 Huw Davies
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! The bitmap file/memory format and pixel buffers.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use zerocopy::FromBytes;

use crate::gdi32::COLORREF;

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
        (self.biHeight as i32).unsigned_abs()
    }

    pub fn is_bottom_up(&self) -> bool {
        (self.biHeight as i32) > 0
    }

    /// The guest's biCompression: a value BI doesn't name is Err (issue 1600: never a panic).
    pub fn compression(&self) -> Result<BI, u32> {
        BI::try_from(self.biCompression)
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
    /// 16- and 32-bit pixels' red, green and blue masks: BI_BITFIELDS's when `bitfields`, else
    /// the 5-5-5 default (BI_RGB; 32-bit BI_RGB pixels are read as B,G,R,X).
    pub masks: [u32; 3],
    /// `masks` are the bitmap's BI_BITFIELDS masks (a DIB the program described so, at 16 or
    /// 32 bits), not the 5-5-5 default.
    pub bitfields: bool,
    /// A DIB section (CreateDIBSection): GetObject describes it as a DIBSECTION, with its bits.
    pub dib: bool,
    /// Its bits belong to someone else (a DirectDraw surface's GetDC): DeleteObject leaves them,
    /// as a DIB section over a caller's section isn't freed with it.
    pub foreign_bits: bool,
    /// The bytes from one row to the next when they aren't the width's DIB stride: a
    /// DirectDraw surface's pitch (Wine: dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory,
    /// bmWidthBytes = desc->Pitch; issue 1330). None: derived from the width.
    pub pitch: Option<u32>,
}

/// BI_RGB's 16-bit layout. Wine: dlls/win32u/dibdrv/dc.c bit_fields_555
pub const MASKS_555: [u32; 3] = [0x7c00, 0x03e0, 0x001f];

// provenance: wine-port dlls/win32u/dibdrv/primitives.c get_field (lines 2069-2079), dlls/win32u/dibdrv/dc.c calc_shift_and_len (lines 39-63) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// One colour field of a pixel scaled to 8 bits: a field wider than 8 bits keeps its top 8, a
/// narrower one has its top bits repeated into the low ones (0x1f -> 0xff). Wine: dlls/win32u/dibdrv/primitives.c get_field, with
/// dibdrv/dc.c calc_shift_and_len's shift and length.
pub(crate) fn field(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let len = mask.wrapping_shr(shift).trailing_ones();
    // get_field: shift by shift - (8 - len), so the field's top 8 bits land in the low byte (a
    // wider field drops its low bits, a narrower one moves up); field_masks[len] keeps those
    // 8 (or len) bits; the top bits are then repeated below.
    // (shift + len <= 32, so shift + len - 8 is in -8..=24.)
    let v = match (shift.saturating_add(len)).checked_sub(8) {
        Some(down) => pixel.checked_shr(down).unwrap_or(0),
        None => pixel
            .checked_shl(8u32.saturating_sub(shift.saturating_add(len)))
            .unwrap_or(0),
    };
    let keep = if len >= 8 {
        0xff
    } else {
        0xffu32.checked_shl(8u32.saturating_sub(len)).unwrap_or(0) & 0xff
    };
    let v = v & keep;
    (v | v.checked_shr(len).unwrap_or(0)) as u8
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

/// BI_BITFIELDS's red, green and blue masks at the start of `buf`.
fn read_masks(buf: &[u8]) -> [u32; 3] {
    let mut masks = [0u32; 3];
    for (m, b) in masks.iter_mut().zip(buf.chunks_exact(4)) {
        *m = <[u8; 4]>::try_from(b).map_or(0, u32::from_le_bytes);
    }
    masks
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
            masks: MASKS_555,
            bitfields: false,
            dib: false,
            foreign_bits: false,
            pitch: None,
        }
    }

    pub fn is_simple(&self) -> bool {
        self.is_bottom_up == false && self.bit_count == 32 && self.palette.len() == 0
    }

    pub fn stride(&self) -> u32 {
        match self.pitch {
            Some(pitch) => pitch,
            // Bitmap row stride is padded out to 4 bytes per row.
            None => {
                (self
                    .width
                    .saturating_mul(u32::from(self.bit_count))
                    .saturating_add(31)
                    & !31)
                    >> 3
            }
        }
    }

    pub fn pixels_len(&self) -> usize {
        self.height.saturating_mul(self.stride()) as usize
    }

    pub fn pixels_range(&self) -> std::ops::Range<usize> {
        self.pixels as usize..self.pixels as usize + self.pixels_len()
    }

    pub fn pixels_mut<'a>(&self, memory: &'a mut runtime::Memory) -> &'a mut [u8] {
        &mut memory.bytes[self.pixels_range()]
    }

    /// A packed DIB (a BITMAPINFO or BITMAPCOREINFO, its color table, then its bits) at the start
    /// of `buf`: the bitmap and the bytes after the color table, at most the image's size (fewer
    /// when `buf` ends first: callers whose bits live elsewhere, CreateDIBSection and
    /// SetDIBitsToDevice, pass the guest memory from the header on).
    ///
    /// None for a header Wine refuses or `buf` too short for the header or color table (Wine:
    /// dlls/win32u/dib.c bitmapinfoheader_from_user_bitmapinfo, a BITMAPCOREHEADER or a header
    /// at least a BITMAPINFOHEADER's size; bitmapinfo_from_user_bitmapinfo, the color table
    /// biClrUsed entries but at most 1 << biBitCount, none above 8 bits).
    pub fn parse(buf: &[u8]) -> Option<(Self, &[u8])> {
        use zerocopy::FromBytes;
        let (header_size, _) = <u32>::read_from_prefix(buf).ok()?;
        match header_size {
            12 => {
                let (header, rest) = BITMAPCOREHEADER::read_from_prefix(buf).ok()?;
                Self::parseBMPv2(&header, rest)
            }
            40 => {
                let (header, rest) = BITMAPINFOHEADER::read_from_prefix(buf).ok()?;
                // BI_BITFIELDS (3): three color masks follow a BITMAPINFOHEADER.
                let (masks, rest) = if header.biCompression == 3 {
                    (read_masks(rest), rest.get(12..)?)
                } else {
                    (MASKS_555, rest)
                };
                let (mut bitmap, pixels) = Self::parseBMPv3(&header, rest)?;
                bitmap.masks = masks;
                bitmap.bitfields = header.biCompression == 3;
                Some((bitmap, pixels))
            }
            // BITMAPV4HEADER (108) / BITMAPV5HEADER (124), and any other header longer than a
            // BITMAPINFOHEADER (Wine: dlls/win32u/dib.c bitmapinfoheader_from_user_bitmapinfo
            // takes every biSize >= sizeof(BITMAPINFOHEADER): V2's 52, V3's 56...): a
            // BITMAPINFOHEADER followed by color masks and colorspace/gamma fields. We read the
            // core and skip the extras, the masks included (they are part of these headers); the
            // palette (if any) and pixels follow the full header.
            n if n > 40 => {
                let (header, _) = BITMAPINFOHEADER::read_from_prefix(buf).ok()?;
                let rest = buf.get(header_size as usize..)?;
                let (mut bitmap, pixels) = Self::parseBMPv3(&header, rest)?;
                if header.biCompression == 3 {
                    bitmap.masks = read_masks(buf.get(40..).unwrap_or_default());
                    bitmap.bitfields = true;
                }
                Some((bitmap, pixels))
            }
            _ => None,
        }
    }

    /// The image's bytes after the color table: `height` rows of `stride`, or as many of them as
    /// `buf` has.
    fn image_bytes(buf: &[u8], height: u32, stride: usize) -> &[u8] {
        let size = (height as usize).saturating_mul(stride);
        buf.get(..size).unwrap_or(buf)
    }

    /// buf is the bytes following the header.
    fn parseBMPv2<'a>(header: &BITMAPCOREHEADER, buf: &'a [u8]) -> Option<(Self, &'a [u8])> {
        // A core header's color table is 1 << bcBitCount RGBTRIPLEs up to 8 bits, else none.
        let palette_len = if header.bcBitCount <= 8 {
            1usize << header.bcBitCount
        } else {
            0
        };
        let (palette, buf) = <[[u8; 3]]>::ref_from_prefix_with_elems(buf, palette_len).ok()?; // RGBTRIPLE
        let palette = palette
            .into_iter()
            .map(|&[b, g, r]| COLORREF::from_rgb(r, g, b))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let pixels = Self::image_bytes(buf, header.bcHeight as u32, header.stride());
        let bitmap = Bitmap {
            width: header.bcWidth as u32,
            height: header.bcHeight as u32,
            is_bottom_up: true, // MSDN: "BITMAPCOREHEADER bitmaps cannot be top-down bitmaps"
            bit_count: header.bcBitCount as u8,
            palette,
            pixels: 0,
            bgrx: true,
            masks: MASKS_555,
            bitfields: false,
            dib: false,
            foreign_bits: false,
            pitch: None,
        };
        Some((bitmap, pixels))
    }

    /// buf is the bytes following the header and, for BI_BITFIELDS, its color masks.
    fn parseBMPv3<'a>(header: &BITMAPINFOHEADER, buf: &'a [u8]) -> Option<(Self, &'a [u8])> {
        match header.biCompression {
            c if c == BI::RGB as u32 => {}
            3 => {} // BI_BITFIELDS: the caller skipped the masks
            // BI_RLE8, BI_RLE4, BI_JPEG, BI_PNG: not decoded; the bits are taken as BI_RGB's.
            _ => crate::faked::faked!(
                "gdi32",
                "a compressed DIB (RLE, JPEG, PNG): its bits are read as uncompressed"
            ),
        }
        // Wine: bitmapinfo_from_user_bitmapinfo: biClrUsed entries (0: all), at most
        // 1 << biBitCount; no color table above 8 bits.
        let palette_len = if header.biBitCount <= 8 {
            let max = 1usize << header.biBitCount;
            match header.biClrUsed as usize {
                0 => max,
                n => n.min(max),
            }
        } else {
            0 // true color
        };

        let (palette, buf) = <[[u8; 4]]>::ref_from_prefix_with_elems(buf, palette_len).ok()?; // RGBQUAD
        // provenance: wine-informed dlls/win32u/dib.c bitmapinfo_from_user_bitmapinfo (LGPL-2.1-or-later)
        // The table is 1 << biBitCount entries, those past biClrUsed black (Wine:
        // bitmapinfo_from_user_bitmapinfo's memset of the rest up to max_colors; a DIB section
        // of 4 colours has 256, which SetDIBColorTable can set).
        let max_colors = if header.biBitCount <= 8 {
            1usize << header.biBitCount
        } else {
            0
        };
        let palette = palette
            .into_iter()
            .map(|&[b, g, r, _]| COLORREF::from_rgb(r, g, b))
            .chain(std::iter::repeat(COLORREF::default()))
            .take(max_colors)
            .collect::<Vec<_>>()
            .into_boxed_slice();

        let pixels = Self::image_bytes(buf, header.height(), header.stride());
        let bitmap = Bitmap {
            width: header.biWidth,
            height: header.height(),
            is_bottom_up: header.is_bottom_up(),
            bit_count: header.biBitCount as u8,
            palette,
            pixels: 0,
            bgrx: true,
            masks: MASKS_555,
            bitfields: false,
            dib: false,
            foreign_bits: false,
            pitch: None,
        };
        Some((bitmap, pixels))
    }

    /// Row `y`'s pixels x1..x2 as RGBA into `dst` (4 bytes each). Pixels past the row's data
    /// read as black; nothing here panics on a short buffer.
    pub fn read_pixels(&self, pixels: &[u8], y: u32, x1: u32, x2: u32, dst: &mut [u8]) {
        let row_at = (y as usize).saturating_mul(self.stride() as usize);
        let row = pixels.get(row_at..).unwrap_or_default();
        let bytes = |at: usize, n: usize| row.get(at..at.saturating_add(n));
        let put = |d: &mut [u8], v: [u8; 4]| {
            for (o, v) in d.iter_mut().zip(v) {
                *o = v;
            }
        };
        let xs = (x1..x2).map(|x| x as usize);
        match self.bit_count {
            32 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let s = bytes(x.saturating_mul(4), 4)
                        .and_then(|b| <[u8; 4]>::try_from(b).ok())
                        .unwrap_or_default();
                    // Wine: pixel_to_colorref_masks for BI_BITFIELDS (0x3ff00000 and other
                    // layouts than 8-8-8), pixel_to_colorref_888 for B, G, R, X.
                    put(
                        d,
                        if self.bitfields {
                            let p = u32::from_le_bytes(s);
                            let [r, g, b] = self.masks.map(|m| field(p, m));
                            [r, g, b, 0xff]
                        } else if self.bgrx {
                            [s[2], s[1], s[0], 0xff]
                        } else {
                            s
                        },
                    );
                }
            }
            8 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let i = row.get(x).copied().unwrap_or(0) as usize;
                    put(
                        d,
                        self.palette.get(i).copied().unwrap_or_default().to_pixel(),
                    );
                }
            }
            4 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let b = row.get(x.wrapping_shr(1)).copied().unwrap_or(0);
                    let i = if x & 1 == 0 {
                        b.wrapping_shr(4)
                    } else {
                        b & 0xf
                    } as usize;
                    put(
                        d,
                        self.palette.get(i).copied().unwrap_or_default().to_pixel(),
                    );
                }
            }
            // Wine: dlls/win32u/dibdrv/primitives.c pixel_to_colorref_masks (16 bpp: its
            // masks, 5-5-5 for BI_RGB; Deus Ex's 16-bit modes).
            16 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let p = bytes(x.saturating_mul(2), 2)
                        .and_then(|b| <[u8; 2]>::try_from(b).ok())
                        .map_or(0, u16::from_le_bytes) as u32;
                    let [r, g, b] = self.masks.map(|m| field(p, m));
                    put(d, [r, g, b, 0xff]);
                }
            }
            // Wine: pixel_to_colorref_888 (B, G, R bytes).
            24 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let s = bytes(x.saturating_mul(3), 3)
                        .and_then(|b| <[u8; 3]>::try_from(b).ok())
                        .unwrap_or_default();
                    put(d, [s[2], s[1], s[0], 0xff]);
                }
            }
            // Wine: pixel_to_colorref_colortable at 1 bpp (the high bit is the leftmost pixel).
            1 => {
                for (x, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    let b = row.get(x.wrapping_shr(3)).copied().unwrap_or(0);
                    let bit = 0x80u8.checked_shr((x & 7) as u32).unwrap_or(0);
                    let i = usize::from(b & bit != 0);
                    put(
                        d,
                        self.palette.get(i).copied().unwrap_or_default().to_pixel(),
                    );
                }
            }
            n => {
                // Not a DIB depth Windows has (1, 4, 8, 16, 24, 32): nothing to read.
                log::warn!("read_pixels: {n} bits per pixel");
                crate::faked::faked!("gdi32", "read_pixels: unsupported depth: black");
                for (_, d) in xs.zip(dst.chunks_exact_mut(4)) {
                    put(d, [0, 0, 0, 0]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info_header(size: u32, w: i32, h: i32, bpp: u16, clr_used: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&bpp.to_le_bytes());
        buf.extend_from_slice(&[0; 16]); // compression, size image, ppm x/y
        buf.extend_from_slice(&clr_used.to_le_bytes());
        buf.extend_from_slice(&[0; 4]);
        buf
    }

    /// Wine's gdi32 bitmap.c (test_dibsections and friends) hands GDI headers whose image is far
    /// larger than the buffer, a biClrUsed past the color table's limit, and sizes Wine refuses:
    /// parse gives what the buffer has, or None, and never panics (bitmap.c ended in a slice
    /// panic here).
    #[test]
    fn short_and_odd_headers_dont_panic() {
        // An image larger than the buffer (as CreateDIBSection's, whose bits live elsewhere).
        let buf = info_header(40, 0x7fff_ffff, 0x7fff_ffff, 32, 0);
        let (bitmap, px) = Bitmap::parse(&buf).unwrap();
        assert_eq!(bitmap.width, 0x7fff_ffff);
        assert!(px.is_empty());
        let mut buf = info_header(40, 4, -i32::MAX, 32, 0);
        buf.extend_from_slice(&[7; 16]);
        assert_eq!(Bitmap::parse(&buf).unwrap().1, &[7; 16][..]);
        assert_eq!(
            Bitmap::parse(&info_header(40, 1, i32::MIN, 32, 0))
                .unwrap()
                .0
                .height,
            1 << 31
        );
        // biClrUsed above 1 << biBitCount: 1 << biBitCount entries (Wine:
        // bitmapinfo_from_user_bitmapinfo).
        let mut buf = info_header(40, 1, 1, 1, 0xffff_ffff);
        buf.extend_from_slice(&[0; 8 + 4]);
        assert_eq!(Bitmap::parse(&buf).unwrap().0.palette.len(), 2);
        // A color table the buffer doesn't hold, a header Wine refuses, too short a buffer.
        assert!(Bitmap::parse(&info_header(40, 1, 1, 8, 0)).is_none());
        assert!(Bitmap::parse(&info_header(20, 1, 1, 32, 0)).is_none());
        assert!(Bitmap::parse(&[40, 0, 0]).is_none());
        // A 24-bit core header has no color table.
        let mut core = Vec::new();
        core.extend_from_slice(&12u32.to_le_bytes());
        core.extend_from_slice(&[1, 0, 1, 0, 1, 0, 24, 0]);
        core.extend_from_slice(&[1, 2, 3, 0]);
        let (bitmap, px) = Bitmap::parse(&core).unwrap();
        assert!(bitmap.palette.is_empty());
        assert_eq!(px, &[1, 2, 3, 0][..]);
    }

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

        let (bitmap, px) = Bitmap::parse(&buf).unwrap();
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

        let (bitmap, px) = Bitmap::parse(&buf).unwrap();
        assert_eq!(bitmap.bit_count, 16);
        assert_eq!(px, &pixels[..]);
    }

    /// 16-bit pixels as Wine reads them (dlls/win32u/dibdrv/primitives.c
    /// pixel_to_colorref_555 / _masks): 5-5-5 for BI_RGB, the BI_BITFIELDS masks (5-6-5)
    /// otherwise, each field's top bits repeated into the low ones; 24-bit as B, G, R.
    #[test]
    fn read_16_and_24_bpp() {
        let px555 = |r: u32, g: u32, b: u32| ((r << 10) | (g << 5) | b) as u16;
        let mut bmp = Bitmap::new_simple(3, 1, 0);
        bmp.bit_count = 16;
        let mut src = Vec::new();
        for p in [px555(0x1f, 0, 0), px555(0, 0x10, 0), px555(1, 2, 3)] {
            src.extend_from_slice(&p.to_le_bytes());
        }
        src.resize(8, 0);
        let mut dst = [0u8; 12];
        bmp.read_pixels(&src, 0, 0, 3, &mut dst);
        assert_eq!(
            dst,
            [0xff, 0, 0, 0xff, 0, 0x84, 0, 0xff, 0x08, 0x10, 0x18, 0xff]
        );
        // 5-6-5 (BI_BITFIELDS): pure green is 0x07e0.
        bmp.masks = [0xf800, 0x07e0, 0x001f];
        let src = [0xe0, 0x07, 0x1f, 0xf8, 0, 0, 0, 0];
        bmp.read_pixels(&src, 0, 0, 2, &mut dst[..8]);
        assert_eq!(&dst[..8], &[0, 0xff, 0, 0xff, 0xff, 0, 0xff, 0xff]);
        // 24 bits: B, G, R.
        bmp.bit_count = 24;
        bmp.read_pixels(&[1, 2, 3, 0], 0, 0, 1, &mut dst[..4]);
        assert_eq!(&dst[..4], &[3, 2, 1, 0xff]);
    }
}
