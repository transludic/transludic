// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The DDS, TGA and BMP readers, ported from Wine (the PNG and JPEG paths are this project's).
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/d3dx_helpers.c:
//   Copyright 2025 Connor McAdams for CodeWeavers
// Wine 12.0-rc1 dlls/d3dx9_36/util.c:
//   Copyright (C) 2009 Tony Wasserka
// Wine 12.0-rc1 dlls/windowscodecs/bmpdecode.c:
//   Copyright 2009 Vincent Povirk for CodeWeavers
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! Image files as D3DX reads them: Wine's d3dx_image (dlls/d3dx9_36/d3dx_helpers.c
//! d3dx_image_init, d3dx_image_get_pixels; util.c d3dximage_info_from_d3dx_image).
//!
//! DDS and TGA are Wine's own readers, ported. BMP, DIB, PNG and JPEG go through
//! windowscodecs (WIC) in Wine; here they are decoded to the pixel format WIC's decoder reports,
//! with the bytes its CopyPixels gives:
//! - BMP/DIB: Wine's windowscodecs/bmpdecode.c, ported (header kinds, bitfields, RLE4/RLE8 to
//!   32bpp BGR, palettes).
//! - PNG: the png crate, without transformations, then libpng's as Wine's libpng.c sets them
//!   (16-bit samples little-endian as png_set_swap, BGR order as png_set_bgr, tRNS and
//!   grey+alpha expanded to RGBA, palettes kept as indices). Neither applies gAMA, so gamma
//!   matches. CRC errors are ignored, as PNG_CRC_QUIET_USE.
//! - JPEG: zune-jpeg, to 24bpp BGR or 8bpp grey as libjpeg.c asks libjpeg for. The pixels can
//!   differ from libjpeg's by rounding: zune-jpeg's IDCT and chroma upsampling are its own, not
//!   libjpeg's JDCT_ISLOW and fancy upsampling (no faked!: same format and size, colours
//!   within a step or two; issue 342).
//! - TIFF, GIF and HD Photo: Wine decodes them through WIC; there is no decoder here, so they
//!   are D3DXERR_INVALIDDATA through faked!.

use super::pixel::{self, Id, Px};
use crate::faked::faked;

// provenance-begin: wine-data/fact include/d3dx9tex.h D3DXIMAGE_FILEFORMAT, D3DRESOURCETYPE
pub(super) const D3DXERR_INVALIDDATA: u32 = 0x8876_0b59;
const E_NOTIMPL: u32 = 0x8000_4001;
pub(super) const E_FAIL: u32 = 0x8000_4005;
/// What Wine's PNG decoder answers for a file libpng refuses.
pub(super) const WINCODEC_ERR_UNKNOWNIMAGEFORMAT: u32 = 0x8898_2f07;

/// D3DXIMAGE_FILEFORMAT.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Iff {
    Bmp = 0,
    Jpg = 1,
    Tga = 2,
    Png = 3,
    Dds = 4,
    Dib = 6,
}

/// D3DRESOURCETYPE of an image: D3DRTYPE_TEXTURE, _VOLUMETEXTURE, _CUBETEXTURE.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Rtype {
    Texture = 3,
    Volume = 4,
    Cube = 5,
}
// provenance-end

// provenance: wine-port dlls/d3dx9_36/d3dx9_private.h struct d3dx_image (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's struct d3dx_image: the pixels from the first one D3DX reads, every mip level of each
/// layer (cube face) in turn.
pub(super) struct Image {
    pub format: Id,
    pub size: [u32; 3],
    pub mip_levels: u32,
    pub layer_count: u32,
    layer_pitch: u32,
    pub rtype: Rtype,
    pub iff: Iff,
    pixels: Vec<u8>,
    palette: Option<Vec<[u8; 4]>>,
}

/// D3DXIMAGE_INFO { Width, Height, Depth, MipLevels, Format, ResourceType, ImageFileFormat }.
pub(super) type Info = [u32; 7];

fn le16(b: &[u8], at: usize) -> u32 {
    b.get(at..at.wrapping_add(2)).map_or(0, |w| {
        u32::from(w.first().copied().unwrap_or(0)) | u32::from(w.get(1).copied().unwrap_or(0)) << 8
    })
}

fn le32(b: &[u8], at: usize) -> u32 {
    let mut v = [0u8; 4];
    if let Some(w) = b.get(at..at.wrapping_add(4)) {
        for (d, s) in v.iter_mut().zip(w) {
            *d = *s;
        }
    }
    u32::from_le_bytes(v)
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_get_next_mip_level_size.
pub(super) fn next_mip(s: [u32; 3]) -> [u32; 3] {
    s.map(|v| (v >> 1).max(1))
}

/// Loop turns the level sums took on this thread (tests bound the work the declared count costs).
#[cfg(test)]
thread_local! {
    pub(super) static LEVEL_STEPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One turn of a level sum's loop, counted in tests.
#[inline]
fn count_level_step() {
    #[cfg(test)]
    LEVEL_STEPS.with(|c| c.set(c.get().wrapping_add(1)));
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_calculate_layer_pixels_size (lines 529-555) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_calculate_layer_pixels_size (uint32 arithmetic).
pub(super) fn layer_size(id: Id, size: [u32; 3], mips: u32) -> u32 {
    let d = pixel::desc(id);
    let mut dims = size;
    let mut total = 0u32;
    for left in (0..mips).rev() {
        count_level_step();
        let (_, slice) = d.pitch_size(dims[0], dims[1]);
        let level = slice.wrapping_mul(dims[2]);
        total = total.wrapping_add(level);
        if dims == [1, 1, 1] {
            // Every level after 1x1x1 is the same size: the declared count may be billions.
            total = total.wrapping_add(level.wrapping_mul(left));
            break;
        }
        dims = next_mip(dims);
    }
    total
}

/// The bytes `mips` levels of a layer need as Microsoft's d3dx9_27 counts them: each level's
/// size wraps in 32 bits, as `layer_size`'s, but their sum doesn't. A 0x80000001-square
/// X8R8G8B8 file needs 4 bytes (Wine's test_dds_header_handling 17), a 65536x52430 A8 one with
/// 2 mips 0x100018000, more than the 0x18000 its wrapped total claims
/// (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt, "dds" and "ddswrap4"; issue 982).
fn layer_size_levels(id: Id, size: [u32; 3], mips: u32) -> u64 {
    let d = pixel::desc(id);
    let mut dims = size;
    let mut total = 0u64;
    for left in (0..mips).rev() {
        count_level_step();
        let (_, slice) = d.pitch_size(dims[0], dims[1]);
        let level = u64::from(slice.wrapping_mul(dims[2]));
        total = total.saturating_add(level);
        if dims == [1, 1, 1] {
            // Every level after 1x1x1 is the same size: the declared count may be billions.
            total = total.saturating_add(level.saturating_mul(u64::from(left)));
            break;
        }
        dims = next_mip(dims);
    }
    total
}

// ---- DDS ----

// provenance-begin: wine-data/fact dlls/d3dx9_36/d3dx_helpers.c DDS defines
const DDS_PF_ALPHA: u32 = 0x1;
const DDS_PF_ALPHA_ONLY: u32 = 0x2;
const DDS_PF_FOURCC: u32 = 0x4;
const DDS_PF_INDEXED: u32 = 0x20;
const DDS_PF_RGB: u32 = 0x40;
const DDS_PF_LUMINANCE: u32 = 0x20000;
const DDS_PF_BUMPLUMINANCE: u32 = 0x40000;
const DDS_PF_BUMPDUDV: u32 = 0x80000;
const DDS_DEPTH: u32 = 0x80_0000;
const DDS_CAPS2_CUBEMAP: u32 = 0x200;
const DDS_CAPS2_CUBEMAP_ALL_FACES: u32 = 0xfc00;
const DDS_HEADER_SIZE: usize = 128;
// provenance-end
const DDS_PALETTE_SIZE: usize = 1024;

const fn cc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

// provenance: wine-data dlls/d3dx9_36/d3dx_helpers.c dds_pixel_formats[] (lines 240-307) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c dds_pixel_formats: (flags, fourcc, bpp, rmask, gmask,
/// bmask, amask) and the format. The BC4/BC5 fourccs are d3dx10+ formats with no D3DFORMAT:
/// Wine reads them and then fails d3dximage_info_from_d3dx_image (D3DXERR_INVALIDDATA), what
/// None gives here.
#[rustfmt::skip]
const DDS_FORMATS: &[([u32; 7], Option<Id>)] = &[
    ([DDS_PF_FOURCC, cc(b"UYVY"), 0, 0, 0, 0, 0], Some(Id::Uyvy)),
    ([DDS_PF_FOURCC, cc(b"YUY2"), 0, 0, 0, 0, 0], Some(Id::Yuy2)),
    ([DDS_PF_FOURCC, cc(b"RGBG"), 0, 0, 0, 0, 0], Some(Id::R8G8B8G8)),
    ([DDS_PF_FOURCC, cc(b"GRGB"), 0, 0, 0, 0, 0], Some(Id::G8R8G8B8)),
    ([DDS_PF_FOURCC, cc(b"DXT1"), 0, 0, 0, 0, 0], Some(Id::Dxt1)),
    ([DDS_PF_FOURCC, cc(b"DXT2"), 0, 0, 0, 0, 0], Some(Id::Dxt2)),
    ([DDS_PF_FOURCC, cc(b"DXT3"), 0, 0, 0, 0, 0], Some(Id::Dxt3)),
    ([DDS_PF_FOURCC, cc(b"DXT4"), 0, 0, 0, 0, 0], Some(Id::Dxt4)),
    ([DDS_PF_FOURCC, cc(b"DXT5"), 0, 0, 0, 0, 0], Some(Id::Dxt5)),
    ([DDS_PF_FOURCC, cc(b"BC4U"), 0, 0, 0, 0, 0], None),
    ([DDS_PF_FOURCC, cc(b"BC4S"), 0, 0, 0, 0, 0], None),
    ([DDS_PF_FOURCC, cc(b"ATI2"), 0, 0, 0, 0, 0], None),
    ([DDS_PF_FOURCC, cc(b"BC5U"), 0, 0, 0, 0, 0], None),
    ([DDS_PF_FOURCC, cc(b"BC5S"), 0, 0, 0, 0, 0], None),
    ([DDS_PF_FOURCC, 0x24, 0, 0, 0, 0, 0], Some(Id::R16G16B16A16)),
    ([DDS_PF_FOURCC, 0x6e, 0, 0, 0, 0, 0], Some(Id::U16V16W16Q16)),
    ([DDS_PF_FOURCC, 0x6f, 0, 0, 0, 0, 0], Some(Id::R16F)),
    ([DDS_PF_FOURCC, 0x70, 0, 0, 0, 0, 0], Some(Id::R16G16F)),
    ([DDS_PF_FOURCC, 0x71, 0, 0, 0, 0, 0], Some(Id::R16G16B16A16F)),
    ([DDS_PF_FOURCC, 0x72, 0, 0, 0, 0, 0], Some(Id::R32F)),
    ([DDS_PF_FOURCC, 0x73, 0, 0, 0, 0, 0], Some(Id::R32G32F)),
    ([DDS_PF_FOURCC, 0x74, 0, 0, 0, 0, 0], Some(Id::R32G32B32A32F)),
    ([DDS_PF_FOURCC, 0x75, 0, 0, 0, 0, 0], Some(Id::U8V8Cx)),
    ([DDS_PF_RGB, 0, 8, 0xe0, 0x1c, 0x03, 0], Some(Id::B2G3R3)),
    ([DDS_PF_RGB, 0, 16, 0xf800, 0x07e0, 0x001f, 0], Some(Id::B5G6R5)),
    ([DDS_PF_RGB, 0, 16, 0x7c00, 0x03e0, 0x001f, 0], Some(Id::B5G5R5X1)),
    ([DDS_PF_RGB, 0, 16, 0x0f00, 0x00f0, 0x000f, 0], Some(Id::B4G4R4X4)),
    ([DDS_PF_RGB, 0, 24, 0xff0000, 0x00ff00, 0x0000ff, 0], Some(Id::B8G8R8)),
    ([DDS_PF_RGB, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0], Some(Id::B8G8R8X8)),
    ([DDS_PF_RGB, 0, 32, 0x0000ffff, 0xffff0000, 0, 0], Some(Id::R16G16)),
    ([DDS_PF_RGB, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0], Some(Id::R8G8B8X8)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x00e0, 0x001c, 0x0003, 0xff00], Some(Id::B2G3R3A8)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x7c00, 0x03e0, 0x001f, 0x8000], Some(Id::B5G5R5A1)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x0f00, 0x00f0, 0x000f, 0xf000], Some(Id::B4G4R4A4)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0xff000000], Some(Id::B8G8R8A8)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0xff000000], Some(Id::R8G8B8A8)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000], Some(Id::R10G10B10A2)),
    ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x000003ff, 0x000ffc00, 0x3ff00000, 0xc0000000], Some(Id::B10G10R10A2)),
    ([DDS_PF_INDEXED, 0, 8, 0, 0, 0, 0], Some(Id::P8)),
    ([DDS_PF_INDEXED | DDS_PF_ALPHA, 0, 16, 0, 0, 0, 0xff00], Some(Id::P8A8)),
    ([DDS_PF_LUMINANCE, 0, 8, 0x00ff, 0, 0, 0], Some(Id::L8)),
    ([DDS_PF_LUMINANCE, 0, 16, 0xffff, 0, 0, 0], Some(Id::L16)),
    ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 8, 0x000f, 0, 0, 0x00f0], Some(Id::L4A4)),
    ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 16, 0x00ff, 0, 0, 0xff00], Some(Id::L8A8)),
    ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 8, 0x00ff, 0, 0, 0xff00], Some(Id::L8A8)),
    ([DDS_PF_ALPHA_ONLY, 0, 8, 0, 0, 0, 0xff], Some(Id::A8)),
    ([DDS_PF_BUMPDUDV, 0, 16, 0x000000ff, 0x0000ff00, 0, 0], Some(Id::U8V8)),
    ([DDS_PF_BUMPDUDV, 0, 32, 0x0000ffff, 0xffff0000, 0, 0], Some(Id::U16V16)),
    ([DDS_PF_BUMPDUDV, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0xff000000], Some(Id::U8V8W8Q8)),
    ([DDS_PF_BUMPDUDV | DDS_PF_ALPHA, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000], Some(Id::U10V10W10A2)),
    ([DDS_PF_BUMPLUMINANCE, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0], Some(Id::U8V8L8X8)),
];

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [dds pixel format lookup] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_pixel_format_id_from_dds_pixel_format, `pf` as
/// (flags, fourcc, bpp, rmask, gmask, bmask, amask). None: unknown (or BC4/BC5).
fn from_dds_pixel_format(pf: [u32; 7]) -> Option<Id> {
    let [flags, fourcc, bpp, r, g, b, a] = pf;
    let flags = if flags & DDS_PF_FOURCC != 0 {
        DDS_PF_FOURCC
    } else {
        flags
    };
    let alpha = pf[0] & DDS_PF_ALPHA != 0;
    for (t, id) in DDS_FORMATS {
        let [tf, tfourcc, tbpp, tr, tg, tb, ta] = *t;
        if flags != tf {
            continue;
        }
        let cmp = |cr: bool, cg: bool, cb: bool, ca: bool| {
            bpp == tbpp
                && !((cr && r != tr) || (cg && g != tg) || (cb && b != tb) || (ca && a != ta))
        };
        let hit = match flags & !DDS_PF_ALPHA {
            DDS_PF_ALPHA_ONLY => cmp(false, false, false, true),
            DDS_PF_FOURCC => fourcc == tfourcc,
            DDS_PF_INDEXED => cmp(false, false, false, alpha),
            DDS_PF_RGB => cmp(true, true, true, alpha),
            DDS_PF_LUMINANCE => cmp(true, false, false, alpha),
            DDS_PF_BUMPLUMINANCE => cmp(true, true, true, false),
            DDS_PF_BUMPDUDV => cmp(true, true, true, true),
            _ => false,
        };
        if hit {
            return *id;
        }
    }
    None
}

// provenance-begin: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_initialize_image_from_dds (lines 1173-1305) (LGPL-2.1-or-later)
/// The PALETTEENTRY[256] at `at` (zeros past the end).
fn palette_at(data: &[u8], at: usize) -> Vec<[u8; 4]> {
    (0..256usize)
        .map(|i| {
            let p = at.wrapping_add(i.wrapping_mul(4));
            let mut e = [0u8; 4];
            for (k, d) in e.iter_mut().enumerate() {
                *d = data.get(p.wrapping_add(k)).copied().unwrap_or(0);
            }
            e
        })
        .collect()
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [d3dx_initialize_image_from_dds] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_initialize_image_from_dds (d3dx9: no DXT10 header).
fn from_dds(data: &[u8], starting_mip: u32, info_only: bool) -> Result<Image, u32> {
    if data.len() < DDS_HEADER_SIZE || le32(data, 76) != 32 {
        return Err(D3DXERR_INVALIDDATA);
    }
    let pf = [76 + 4, 84, 88, 92, 96, 100, 104].map(|o| le32(data, o));
    let indexed = pf[0] & DDS_PF_INDEXED != 0;
    let header_size = if indexed {
        DDS_HEADER_SIZE + DDS_PALETTE_SIZE
    } else {
        DDS_HEADER_SIZE
    };
    let (flags, height, width, depth, mips) = (
        le32(data, 8),
        le32(data, 12),
        le32(data, 16),
        le32(data, 24),
        le32(data, 28),
    );
    let caps2 = le32(data, 112);
    let format = from_dds_pixel_format(pf).ok_or(D3DXERR_INVALIDDATA)?;
    let mut size = [width, height, 1];
    let mut mip_levels = mips.max(1);
    let (rtype, layer_count) = if flags & DDS_DEPTH != 0 {
        size[2] = depth.max(1);
        (Rtype::Volume, 1)
    } else if caps2 & DDS_CAPS2_CUBEMAP != 0 {
        if caps2 & DDS_CAPS2_CUBEMAP_ALL_FACES != DDS_CAPS2_CUBEMAP_ALL_FACES {
            // Wine: "Tried to load a partial cubemap DDS file."
            return Err(D3DXERR_INVALIDDATA);
        }
        (Rtype::Cube, 6)
    } else {
        (Rtype::Texture, 1)
    };
    let layer_pitch = layer_size(format, size, mip_levels);
    if layer_pitch == 0 {
        return Err(D3DXERR_INVALIDDATA);
    }
    let expected = layer_pitch
        .wrapping_mul(layer_count)
        .wrapping_add(header_size as u32);
    if (data.len() as u64) < u64::from(expected) {
        return Err(D3DXERR_INVALIDDATA);
    }
    // Wine's 32-bit total wraps (a 65536x52430 A8 file with 2 mips "needs" 0x18000 bytes) and
    // it then reads past the file; Microsoft's d3dx9_27 refuses such a file
    // (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt, "dds": D3DXERR_INVALIDDATA), as we do
    // whenever the file is shorter than its levels' sum (issue 982).
    let wide = layer_size_levels(format, size, mip_levels)
        .saturating_mul(u64::from(layer_count))
        .saturating_add(header_size as u64);
    if (data.len() as u64) < wide {
        return Err(D3DXERR_INVALIDDATA);
    }
    let palette = indexed.then(|| palette_at(data, DDS_HEADER_SIZE));
    let mut start = header_size;
    if starting_mip != 0 && mip_levels > 1 {
        let d = pixel::desc(format);
        for _ in 0..starting_mip {
            let (_, slice) = d.pitch_size(size[0], size[1]);
            start = start.wrapping_add(slice.wrapping_mul(size[2]) as usize);
            size = next_mip(size);
            mip_levels = mip_levels.wrapping_sub(1);
            if mip_levels == 1 {
                break;
            }
        }
    }
    let pixels = if info_only {
        Vec::new()
    } else {
        data.get(start..).unwrap_or_default().to_vec()
    };
    Ok(Image {
        format,
        size,
        mip_levels,
        layer_count,
        layer_pitch,
        rtype,
        iff: Iff::Dds,
        pixels,
        palette,
    })
}
// provenance-end

// ---- TGA ----

// provenance-begin: wine-data/fact dlls/d3dx9_36/d3dx_helpers.c TGA defines
const TGA_IMAGETYPE_COLORMAPPED: u8 = 1;
const TGA_IMAGETYPE_TRUECOLOR: u8 = 2;
const TGA_IMAGETYPE_GRAYSCALE: u8 = 3;
const TGA_IMAGETYPE_MASK: u8 = 7;
const TGA_IMAGETYPE_RLE: u8 = 8;
const TGA_IMAGE_RIGHTTOLEFT: u8 = 0x10;
const TGA_IMAGE_TOPTOBOTTOM: u8 = 0x20;
// provenance-end
const TGA_HEADER_SIZE: usize = 18;

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [tga reader] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_get_tga_format_for_bpp.
fn tga_format(bpp: u8) -> Option<Id> {
    match bpp {
        15 => Some(Id::B5G5R5X1),
        16 => Some(Id::B5G5R5A1),
        24 => Some(Id::B8G8R8),
        32 => Some(Id::B8G8R8A8),
        _ => None,
    }
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [tga reader] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_image_tga_rle_decode_row: one row from `*pos`.
fn tga_rle_row(
    data: &[u8],
    pos: &mut usize,
    width: u32,
    bpp: usize,
    row: &mut [u8],
) -> Result<(), u32> {
    let mut count = 0u32;
    let mut at = *pos;
    while at < data.len() && count != width {
        let head = data.get(at).copied().unwrap_or(0);
        let n = u32::from(head & 0x7f).wrapping_add(1);
        let packet = 1usize.wrapping_add(if head & 0x80 != 0 {
            bpp
        } else {
            bpp.wrapping_mul(n as usize)
        });
        if packet > data.len().wrapping_sub(at) || count.wrapping_add(n) > width {
            return Err(D3DXERR_INVALIDDATA);
        }
        let body = data
            .get(at.wrapping_add(1)..at.wrapping_add(packet))
            .unwrap_or_default();
        let dst_at = (count as usize).wrapping_mul(bpp);
        if head & 0x80 != 0 {
            for i in 0..n as usize {
                let o = dst_at.wrapping_add(i.wrapping_mul(bpp));
                if let Some(d) = row.get_mut(o..o.wrapping_add(bpp)) {
                    for (d, s) in d.iter_mut().zip(body) {
                        *d = *s;
                    }
                }
            }
        } else if let Some(d) = row.get_mut(dst_at..dst_at.wrapping_add(body.len())) {
            for (d, s) in d.iter_mut().zip(body) {
                *d = *s;
            }
        }
        at = at.wrapping_add(packet);
        count = count.wrapping_add(n);
    }
    if count != width {
        return Err(D3DXERR_INVALIDDATA);
    }
    *pos = at;
    Ok(())
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [d3dx_initialize_image_from_tga] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_initialize_image_from_tga and d3dx_image_tga_decode.
fn from_tga(data: &[u8], info_only: bool) -> Result<Image, u32> {
    if data.len() < TGA_HEADER_SIZE {
        return Err(D3DXERR_INVALIDDATA);
    }
    let h = |i: usize| data.get(i).copied().unwrap_or(0);
    let (id_length, cmap_type, image_type) = (h(0), h(1), h(2));
    let cmap_length = le16(data, 5);
    let cmap_entry = h(7);
    let (width, height, depth, descriptor) = (le16(data, 12), le16(data, 14), h(16), h(17));
    let header_size = TGA_HEADER_SIZE
        .wrapping_add(usize::from(id_length))
        .wrapping_add((cmap_length as usize).wrapping_mul(usize::from(cmap_entry).div_ceil(8)));
    if data.len() < header_size {
        return Err(D3DXERR_INVALIDDATA);
    }
    if cmap_type != 0 && (cmap_type > 1 || cmap_length == 0 || tga_format(cmap_entry).is_none()) {
        return Err(D3DXERR_INVALIDDATA);
    }
    let format = match image_type & TGA_IMAGETYPE_MASK {
        TGA_IMAGETYPE_COLORMAPPED => {
            if depth != 8 || cmap_type == 0 {
                return Err(D3DXERR_INVALIDDATA);
            }
            Id::P8
        }
        TGA_IMAGETYPE_TRUECOLOR => tga_format(depth).ok_or(D3DXERR_INVALIDDATA)?,
        TGA_IMAGETYPE_GRAYSCALE => {
            if depth != 8 {
                return Err(D3DXERR_INVALIDDATA);
            }
            Id::L8
        }
        _ => return Err(D3DXERR_INVALIDDATA),
    };
    let mut img = Image {
        format,
        size: [width, height, 1],
        mip_levels: 1,
        layer_count: 1,
        layer_pitch: 0,
        rtype: Rtype::Texture,
        iff: Iff::Tga,
        pixels: Vec::new(),
        palette: None,
    };
    if info_only {
        return Ok(img);
    }

    let fd = pixel::desc(format);
    let bpp = fd.bpp as usize;
    let right_to_left = descriptor & TGA_IMAGE_RIGHTTOLEFT != 0;
    let bottom_to_top = descriptor & TGA_IMAGE_TOPTOBOTTOM == 0;
    let rle = image_type & TGA_IMAGETYPE_RLE != 0;
    let (row_pitch, slice_pitch) = fd.pitch_size(width, height);
    if !rle && (header_size as u64).wrapping_add(u64::from(slice_pitch)) > data.len() as u64 {
        return Err(D3DXERR_INVALIDDATA);
    }
    if format == Id::P8 {
        // The colour map (TGA's BGR(A) entries) as PALETTEENTRY (RGBA); unused entries 0xff.
        let sd = pixel::desc(tga_format(cmap_entry).unwrap_or(Id::B8G8R8A8));
        let (spitch, sslice) = sd.pitch_size(cmap_length, 1);
        let at = TGA_HEADER_SIZE.wrapping_add(usize::from(id_length));
        let src = Px {
            buf: data.get(at..).unwrap_or_default().to_vec(),
            off: 0,
            row_pitch: spitch,
            slice_pitch: sslice,
            palette: None,
            size: [cmap_length, 1, 1],
            rect: [0, 0, cmap_length as i32, 1],
        };
        let dd = pixel::desc(Id::R8G8B8A8);
        let mut dst = Px {
            buf: vec![0xff; 1024],
            off: 0,
            row_pitch: 1024,
            slice_pitch: 1024,
            palette: None,
            size: [cmap_length, 1, 1],
            rect: [0, 0, cmap_length as i32, 1],
        };
        pixel::load(&mut dst, &dd, &src, &sd, pixel::D3DX_FILTER_NONE, 0)?;
        img.palette = Some(
            dst.buf
                .chunks_exact(4)
                .map(|c| [0, 1, 2, 3].map(|i| c.get(i).copied().unwrap_or(0)))
                .collect(),
        );
    }
    // Wine mallocs the image (E_OUTOFMEMORY past what a 32-bit process gets) and, for RLE, a
    // row; a file whose packets can't cover the image (each byte yields at most 64 pixels: a
    // 2-byte run packet of 128) then fails to decode with D3DXERR_INVALIDDATA, which is
    // answered before allocating.
    if u64::from(slice_pitch) > pixel::MAX_ALLOC {
        return Err(pixel::E_OUTOFMEMORY);
    }
    if rle
        && u64::from(width).saturating_mul(u64::from(height))
            > (data.len().saturating_sub(header_size) as u64).saturating_mul(64)
    {
        return Err(D3DXERR_INVALIDDATA);
    }
    let mut out = pixel::zeroed(u64::from(slice_pitch))?;
    let mut pos = header_size;
    let mut rle_row = pixel::zeroed(u64::from(row_pitch))?;
    for i in 0..height {
        let dst_row = if bottom_to_top {
            height.wrapping_sub(i).wrapping_sub(1)
        } else {
            i
        };
        let row: Vec<u8> = if rle {
            tga_rle_row(data, &mut pos, width, bpp, &mut rle_row)?;
            rle_row.clone()
        } else {
            let r = data
                .get(pos..pos.wrapping_add(row_pitch as usize))
                .unwrap_or_default()
                .to_vec();
            pos = pos.wrapping_add(row_pitch as usize);
            r
        };
        let at = (dst_row as usize).wrapping_mul(row_pitch as usize);
        let Some(dst) = out.get_mut(at..at.wrapping_add(row_pitch as usize)) else {
            continue;
        };
        if right_to_left {
            for j in 0..width as usize {
                let o = j.wrapping_mul(bpp);
                let Some(px) = dst.get_mut(o..o.wrapping_add(bpp)) else {
                    break;
                };
                let s = (width as usize)
                    .wrapping_sub(1)
                    .wrapping_sub(j)
                    .wrapping_mul(bpp);
                if let Some(src) = row.get(s..s.wrapping_add(bpp)) {
                    for (d, v) in px.iter_mut().zip(src) {
                        *d = *v;
                    }
                }
            }
        } else {
            for (d, s) in dst.iter_mut().zip(&row) {
                *d = *s;
            }
        }
    }
    img.pixels = out;
    Ok(img)
}

// ---- BMP and DIB (windowscodecs/bmpdecode.c) ----

/// WIC's decoded frame: its size, the D3DX format of its WIC pixel format (None: one D3DX
/// doesn't take, D3DXERR_INVALIDDATA) and, decoded, its rows top-down at the D3DX format's
/// pitch, with the palette (WICColor ARGB).
struct Wic {
    width: u32,
    height: u32,
    format: Option<Id>,
    pixels: Vec<u8>,
    palette: Vec<u32>,
}

// provenance: wine-port dlls/windowscodecs/bmpdecode.c [BmpDecoder] (LGPL-2.1-or-later)
/// Wine: dlls/windowscodecs/bmpdecode.c BmpDecoder_ReadHeaders, CopyPalette and the
/// BmpFrameDecode_Read* functions. `packed`: a DIB (no BITMAPFILEHEADER). Header errors are
/// E_FAIL, as Wine's.
fn bmp_decode(data: &[u8], packed: bool, decode: bool) -> Result<Wic, u32> {
    let mut image_offset = 0usize;
    let mut at = 0usize;
    if !packed {
        if data.len() < 14 || le16(data, 0) != 0x4d42 {
            return Err(E_FAIL);
        }
        image_offset = le32(data, 10) as usize;
        at = 14;
    }
    // BITMAPV5HEADER, as much of it as the file's header is; zeros past it.
    let size = le32(data, at) as usize;
    if !matches!(size, 12 | 40 | 64 | 108 | 124) || data.len() < at.wrapping_add(size) {
        return Err(E_FAIL);
    }
    let mut bih = [0u8; 124];
    for (d, s) in bih
        .iter_mut()
        .zip(data.get(at..at.wrapping_add(size)).unwrap_or_default())
    {
        *d = *s;
    }
    let mut palette_offset = at.wrapping_add(size);
    let compression = le32(&bih, 16);
    const BI_RGB: u32 = 0;
    const BI_RLE8: u32 = 1;
    const BI_RLE4: u32 = 2;
    const BI_BITFIELDS: u32 = 3;
    if size == 40 && compression == BI_BITFIELDS {
        let masks = palette_offset;
        if data.len() < masks.wrapping_add(12) {
            return Err(E_FAIL);
        }
        for (i, d) in bih.iter_mut().skip(40).take(12).enumerate() {
            *d = data.get(masks.wrapping_add(i)).copied().unwrap_or(0);
        }
        for d in bih.iter_mut().skip(52).take(4) {
            *d = 0;
        }
        palette_offset = palette_offset.wrapping_add(12);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Read {
        Plain,
        Rle8,
        Rle4,
        AbgrAsBgr,
        Rgb8,
        Unsupported,
    }
    use Id::*;
    let core = size == 12;
    let (width, height, bottom_up, bitcount) = if core {
        (le16(&bih, 4), le16(&bih, 6), true, le16(&bih, 10))
    } else {
        let h = le32(&bih, 8) as i32;
        (le32(&bih, 4), h.unsigned_abs(), h > 0, le16(&bih, 14))
    };
    let clr_used = le32(&bih, 32);
    // The WIC pixel format as a D3DX format: P2 (2bppIndexed) is refused by D3DX for BMP.
    let (bpp, read, format): (u32, Read, Option<Id>) = if core {
        let f = match bitcount {
            1 => Some(P1),
            2 => None,
            4 => Some(P4),
            8 => Some(P8),
            24 => Some(B8G8R8),
            _ => None,
        };
        (bitcount, Read::Plain, f)
    } else {
        match compression {
            BI_RGB => {
                let f = match bitcount {
                    1 => Some(P1),
                    2 => None,
                    4 => Some(P4),
                    8 => Some(P8),
                    16 => Some(B5G5R5X1),
                    24 => Some(B8G8R8),
                    32 => Some(B8G8R8X8),
                    _ => None,
                };
                (bitcount, Read::Plain, f)
            }
            BI_RLE8 => (32, Read::Rle8, Some(B8G8R8X8)),
            BI_RLE4 => (32, Read::Rle4, Some(B8G8R8X8)),
            BI_BITFIELDS if size == 64 => (0, Read::Unsupported, None),
            BI_BITFIELDS => {
                let m = [40, 44, 48, 52].map(|o| le32(&bih, o));
                // provenance: wine-data dlls/windowscodecs/bmpdecode.c bitfields_formats[] (lines 779-787) (LGPL-2.1-or-later)
                #[rustfmt::skip]
                let table: [(u32, [u32; 4], Read, Id); 6] = [
                    (16, [0x7c00, 0x3e0, 0x1f, 0], Read::Plain, B5G5R5X1),
                    (16, [0xf800, 0x7e0, 0x1f, 0], Read::Plain, B5G6R5),
                    (32, [0xff0000, 0xff00, 0xff, 0], Read::Plain, B8G8R8X8),
                    (32, [0xff0000, 0xff00, 0xff, 0xff000000], Read::Plain, B8G8R8A8),
                    (32, [0xff000000, 0xff0000, 0xff00, 0xff], Read::AbgrAsBgr, B8G8R8X8),
                    (32, [0xff, 0xff00, 0xff0000, 0], Read::Rgb8, B8G8R8X8),
                // provenance-begin: wine-port dlls/windowscodecs/bmpdecode.c BmpDecoder_ReadHeaders (lines 803-1010), BmpFrameDecode_CopyPalette (204-~260), BmpFrameDecode_Read* (362-777) (LGPL-2.1-or-later)
                ];
                match table
                    .iter()
                    .find(|(b, mm, _, _)| *b == bitcount && *mm == m)
                {
                    Some((_, _, r, f)) => (bitcount, *r, Some(*f)),
                    None => (bitcount, Read::Plain, None),
                }
            }
            _ => (0, Read::Unsupported, None),
        }
    };
    if packed {
        let count = if clr_used != 0 {
            clr_used
        } else if bitcount <= 8 {
            1u32 << (bitcount & 31)
        } else {
            0
        };
        let entry = if core { 3 } else { 4 };
        image_offset = palette_offset.wrapping_add((count as usize).wrapping_mul(entry));
    }
    let mut wic = Wic {
        width,
        height,
        format,
        pixels: Vec::new(),
        palette: Vec::new(),
    };
    if !decode {
        return Ok(wic);
    }

    // CopyPalette.
    if bitcount <= 8 && read == Read::Plain {
        let count = if core || clr_used == 0 {
            1usize << (bitcount & 31)
        } else {
            (clr_used as usize).min(1 << (bitcount & 31))
        };
        let entry = if core { 3 } else { 4 };
        if data.len() < palette_offset.wrapping_add(count.wrapping_mul(entry)) {
            return Err(E_FAIL);
        }
        wic.palette = (0..count)
            .map(|i| {
                let p = palette_offset.wrapping_add(i.wrapping_mul(entry));
                let b = |k: usize| u32::from(data.get(p.wrapping_add(k)).copied().unwrap_or(0));
                0xff00_0000 | b(2) << 16 | b(1) << 8 | b(0)
            })
            .collect();
    }

    // The frame's rows, top-down, (width * bpp + 7) / 8 bytes each (CopyPixels).
    let out_row = (u64::from(width).wrapping_mul(u64::from(bpp)).div_ceil(8)) as usize;
    let mut rows: Vec<u8> = Vec::new();
    match read {
        Read::Unsupported => return Err(E_FAIL),
        Read::Plain | Read::AbgrAsBgr | Read::Rgb8 => {
            let bits = u64::from(width).wrapping_mul(u64::from(bpp));
            let file_row = (bits.div_ceil(32).wrapping_mul(4)) as usize;
            let total = file_row.checked_mul(height as usize).ok_or(E_FAIL)?;
            if bits > u64::from(u32::MAX) || file_row == 0 {
                return Err(E_FAIL);
            }
            let img = data
                .get(image_offset..image_offset.wrapping_add(total))
                .ok_or(E_FAIL)?;
            for y in 0..height as usize {
                let fy = if bottom_up {
                    (height as usize).wrapping_sub(1).wrapping_sub(y)
                } else {
                    y
                };
                let r = img
                    .get(fy.wrapping_mul(file_row)..fy.wrapping_mul(file_row).wrapping_add(out_row))
                    .unwrap_or_default();
                let start = rows.len();
                rows.extend_from_slice(r);
                if read != Read::Plain {
                    for px in rows
                        .get_mut(start..)
                        .unwrap_or_default()
                        .chunks_exact_mut(4)
                    {
                        if let [p0, p1, p2, p3] = px {
                            if read == Read::AbgrAsBgr {
                                (*p0, *p1, *p2, *p3) = (*p1, *p2, *p3, 0);
                            } else {
                                std::mem::swap(p0, p2);
                            }
                        }
                    }
                }
            }
        }
        Read::Rle8 | Read::Rle4 => {
            let (max, rle4) = if read == Read::Rle4 {
                (16u32, true)
            } else {
                (256u32, false)
            };
            let pal_size = if clr_used != 0 && clr_used < max {
                clr_used
            } else {
                max
            } as usize;
            if data.len() < palette_offset.wrapping_add(pal_size.wrapping_mul(4)) {
                return Err(E_FAIL);
            }
            let pal: Vec<u32> = (0..pal_size)
                .map(|i| le32(data, palette_offset.wrapping_add(i.wrapping_mul(4))))
                .collect();
            let color = |i: u8| pal.get(usize::from(i)).copied().unwrap_or(0);
            // Wine: UIntMult(width, 4) and UIntMult(bytesperrow, height) (E_FAIL on overflow),
            // then malloc (E_OUTOFMEMORY).
            let datasize = width
                .checked_mul(4)
                .and_then(|r| r.checked_mul(height))
                .ok_or(E_FAIL)?;
            let n = datasize.wrapping_div(4) as usize;
            if u64::from(datasize) > pixel::MAX_ALLOC {
                return Err(pixel::E_OUTOFMEMORY);
            }
            let mut bgr: Vec<u32> = Vec::new();
            bgr.try_reserve_exact(n).map_err(|_| pixel::E_OUTOFMEMORY)?;
            bgr.resize(n, 0);
            let mut put = |x: &mut u32, y: u32, c: u32| {
                let i = (y as usize)
                    .wrapping_mul(width as usize)
                    .wrapping_add(*x as usize);
                if let Some(p) = bgr.get_mut(i) {
                    *p = c;
                }
                *x = x.wrapping_add(1);
            };
            let mut cur = image_offset;
            let mut byte = || -> Result<u8, u32> {
                let b = data.get(cur).copied().ok_or(E_FAIL)?;
                cur = cur.wrapping_add(1);
                Ok(b)
            };
            let (mut x, mut y) = (0u32, 0u32);
            'rle: while y < height {
                let length = byte()?;
                if length == 0 {
                    let escape = byte()?;
                    match escape {
                        0 => {
                            x = 0;
                            y = y.wrapping_add(1);
                        }
                        1 => break 'rle,
                        2 => {
                            let dx = byte()?;
                            let dy = byte()?;
                            x = x.wrapping_add(u32::from(dx));
                            y = y.wrapping_add(u32::from(dy));
                        }
                        _ if !rle4 => {
                            let mut left = escape;
                            while left > 0 && x < width {
                                left = left.wrapping_sub(1);
                                let i = byte()?;
                                put(&mut x, y, color(i));
                            }
                            if escape & 1 != 0 {
                                byte()?;
                            }
                        }
                        _ => {
                            let mut left = escape;
                            let mut real = 0u8;
                            while left > 0 && x < width {
                                left = left.wrapping_sub(1);
                                let c = byte()?;
                                real = real.wrapping_add(1);
                                put(&mut x, y, color(c >> 4));
                                if left > 0 && x < width {
                                    left = left.wrapping_sub(1);
                                    put(&mut x, y, color(c & 0xf));
                                } else {
                                    break;
                                }
                            }
                            if real & 1 != 0 {
                                byte()?;
                            }
                        }
                    }
                } else {
                    let c = byte()?;
                    let mut left = length;
                    if rle4 {
                        while left > 0 && x < width {
                            left = left.wrapping_sub(1);
                            put(&mut x, y, color(c >> 4));
                            if left > 0 && x < width {
                                left = left.wrapping_sub(1);
                                put(&mut x, y, color(c & 0xf));
                            } else {
                                break;
                            }
                        }
                    } else {
                        while left > 0 && x < width {
                            left = left.wrapping_sub(1);
                            put(&mut x, y, color(c));
                        }
                    }
                }
            }
            // Decoded bottom-up (the file's order): the last row is the top.
            for yy in (0..height as usize).rev() {
                let s = yy.wrapping_mul(width as usize);
                for p in bgr
                    .get(s..s.wrapping_add(width as usize))
                    .unwrap_or_default()
                {
                    rows.extend_from_slice(&p.to_le_bytes());
                }
            }
        }
    }
    wic.pixels = rows;
    Ok(wic)
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c convert_dib_to_bmp (lines 1307-1374) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c convert_dib_to_bmp: a BITMAPFILEHEADER in front of a
/// DIB, or None when the data doesn't start with a known header size.
fn dib_to_bmp(data: &[u8]) -> Option<Vec<u8>> {
    let header_size = le32(data, 0);
    if data.len() < 4 || (data.len() as u64) < u64::from(header_size) {
        return None;
    }
    let offset = match header_size {
        40 | 108 | 124 | 64 => {
            let bitcount = le16(data, 14);
            let mut count = le32(data, 32);
            if count == 0 && bitcount <= 8 {
                count = 1 << (bitcount & 31);
            }
            let mut off = 14u32
                .wrapping_add(header_size)
                .wrapping_add(count.wrapping_mul(4));
            if header_size == 40 && le32(data, 16) == 3 {
                off = off.wrapping_add(12);
            }
            off
        }
        12 => {
            let bitcount = le16(data, 10);
            let count = if bitcount <= 8 {
                1u32 << (bitcount & 31)
            } else {
                0
            };
            14u32
                .wrapping_add(header_size)
                .wrapping_add(count.wrapping_mul(3))
        }
        _ => return None,
    };
    let new_size = (data.len() as u32).wrapping_add(14);
    let mut out = Vec::with_capacity(new_size as usize);
    out.extend_from_slice(&0x4d42u16.to_le_bytes());
    out.extend_from_slice(&new_size.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(data);
    Some(out)
}

// ---- PNG (libpng.c over the png crate) ----

// provenance: wine-informed dlls/windowscodecs/libpng.c png_decoder_initialize (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/windowscodecs/libpng.c png_decoder_initialize: the frame libpng gives with
/// Wine's transformations. With `decode` false (GetImageInfo) only the header is read, as
/// Microsoft's d3dx9_27 does: a file cut inside its IDAT still answers GetImageInfo, one cut
/// before it doesn't (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt "pngcut.*"; Wine's
/// libpng decodes the whole image there and refuses both).
fn png_decode(data: &[u8], decode: bool) -> Result<Wic, u32> {
    use png::{ColorType, Transformations};
    let err = |_| WINCODEC_ERR_UNKNOWNIMAGEFORMAT;
    // Wine's libpng refuses an IHDR wider or taller than 1,000,000 (PNG_USER_WIDTH_MAX and
    // PNG_USER_HEIGHT_MAX, checked below before any row buffer exists); past that, the png
    // crate's own 64 MiB default would refuse images libpng decodes, so its limit is a 32-bit
    // malloc's bound, with the output buffer sized by checked math below.
    let mut dec = png::Decoder::new_with_limits(
        data,
        png::Limits {
            bytes: usize::try_from(pixel::MAX_ALLOC).unwrap_or(usize::MAX),
        },
    );
    dec.set_transformations(Transformations::IDENTITY);
    dec.ignore_checksums(true);
    let mut reader = dec.read_info().map_err(err)?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    // Wine: libpng png_check_IHDR (pnglibconf.h PNG_USER_WIDTH_MAX / PNG_USER_HEIGHT_MAX
    // 1000000) -> windowscodecs/libpng.c: WINCODEC_ERR_UNKNOWNIMAGEFORMAT. Before next_frame,
    // whose scratch row buffer is sized by the width.
    const PNG_USER_DIM_MAX: u32 = 1_000_000;
    if width > PNG_USER_DIM_MAX || height > PNG_USER_DIM_MAX {
        return Err(WINCODEC_ERR_UNKNOWNIMAGEFORMAT);
    }
    let color = info.color_type;
    let depth = info.bit_depth as u32;
    let trns = info.trns.as_ref().map(|t| t.to_vec());
    let plte = info.palette.as_ref().map(|p| p.to_vec());
    let line = reader.output_line_size(width) as u64;
    let raw_len = line.saturating_mul(u64::from(height));
    // The output below, sized from the header before anything is decoded: with the decoded
    // rows it must fit a 32-bit process, or
    // the file is refused (E_OUTOFMEMORY here; Microsoft's d3dx9_27 answers
    // D3DXERR_INVALIDDATA at the API, as our callers do: tools/wineprobe/
    // d3dx9_image_huge.ms-d3dx9_27.txt "png"; issue 983).
    let px = u64::from(width).saturating_mul(u64::from(height));
    let wide = if depth == 16 { 2 } else { 1 };
    let out_len = if color == ColorType::Rgba
        || color == ColorType::GrayscaleAlpha
        || (color == ColorType::Rgb && trns.is_some())
    {
        px.saturating_mul(4).saturating_mul(wide)
    } else if color == ColorType::Grayscale && depth == 16 && trns.is_some() {
        px.saturating_mul(2)
    } else if color == ColorType::Rgb {
        px.saturating_mul(3).saturating_mul(wide)
    } else if color == ColorType::Grayscale && trns.is_none() {
        px
    } else {
        (u64::from(width).saturating_mul(u64::from(depth)))
            .div_ceil(8)
            .saturating_mul(u64::from(height))
    };
    // `decode` false (GetImageInfo): the header only, as Microsoft's answers for a 23000x23000
    // file it can't load (the probe's "png": GetImageInfo D3D_OK); no rows are read or made.
    let (out_len, raw_len, rows_n) = if decode {
        (out_len, raw_len, height as usize)
    } else {
        (0, 0, 0)
    };
    // Rows and output that can't fit a 32-bit process together are refused from the header,
    // before any buffer of that size. A 16-bit grey + tRNS file is counted at 64bppRGBA, as
    // before its output became A8L8, so the probe's 23000x23000 file stays refused.
    // (Microsoft's LoadSurface refuses that file too, but it is truncated: Microsoft's own
    // size limit is unprobed.)
    let bound = if decode && color == ColorType::Grayscale && depth == 16 && trns.is_some() {
        px.saturating_mul(8)
    } else {
        out_len
    };
    if raw_len.saturating_add(bound) > pixel::MAX_ALLOC {
        crate::faked::faked!(
            "d3dx9",
            "PNG whose rows and output don't fit a 32-bit process: refused before decoding (Microsoft's own limit unprobed)"
        );
        return Err(pixel::E_OUTOFMEMORY);
    }
    // The rows first, read one at a time into reserved (untouched) memory: a file whose data
    // stops early fails there, before the output or the rest of the frame is touched. An
    // interlaced file's passes need the whole frame at once (within the bound above).
    let raw = if !decode {
        Vec::new()
    } else if reader.info().interlaced {
        let mut raw = pixel::zeroed(raw_len)?;
        reader.next_frame(&mut raw).map_err(err)?;
        raw
    } else {
        let mut raw = Vec::new();
        raw.try_reserve_exact(usize::try_from(raw_len).map_err(|_| pixel::E_OUTOFMEMORY)?)
            .map_err(|_| pixel::E_OUTOFMEMORY)?;
        while let Some(row) = reader.next_row().map_err(err)? {
            raw.extend_from_slice(row.data());
        }
        if (raw.len() as u64) < raw_len {
            return Err(WINCODEC_ERR_UNKNOWNIMAGEFORMAT);
        }
        raw
    };
    let mut out = Vec::new();
    out.try_reserve_exact(usize::try_from(out_len).map_err(|_| pixel::E_OUTOFMEMORY)?)
        .map_err(|_| pixel::E_OUTOFMEMORY)?;
    let raw_row = raw.len().checked_div(height as usize).unwrap_or(0);

    let sample = |row: &[u8], i: usize| -> u32 {
        if depth == 16 {
            u32::from(row.get(i.wrapping_mul(2)).copied().unwrap_or(0)) << 8
                | u32::from(
                    row.get(i.wrapping_mul(2).wrapping_add(1))
                        .copied()
                        .unwrap_or(0),
                )
        } else {
            u32::from(row.get(i).copied().unwrap_or(0))
        }
    };
    let key16 = |i: usize| -> Option<u32> {
        trns.as_ref().map(|t| {
            u32::from(t.get(i.wrapping_mul(2)).copied().unwrap_or(0)) << 8
                | u32::from(
                    t.get(i.wrapping_mul(2).wrapping_add(1))
                        .copied()
                        .unwrap_or(0),
                )
        })
    };
    let mut wic = Wic {
        width,
        height,
        format: None,
        pixels: Vec::new(),
        palette: Vec::new(),
    };
    let rows = || {
        (0..rows_n).map(|y| {
            raw.get(y.wrapping_mul(raw_row)..y.wrapping_add(1).wrapping_mul(raw_row))
                .unwrap_or_default()
        })
    };
    let push = |out: &mut Vec<u8>, v: u32| {
        if depth == 16 {
            out.extend_from_slice(&(v as u16).to_le_bytes());
        } else {
            out.push(v as u8);
        }
    };
    let rgb_trns = color == ColorType::Rgb && trns.is_some();
    let gray16_trns = color == ColorType::Grayscale && depth == 16 && trns.is_some();
    if gray16_trns {
        // 16-bit grey with a tRNS key: Microsoft's d3dx9_27 gives D3DFMT_A8L8, each grey
        // scaled to 8 bits rounded to nearest (0x1234 -> 0x12, 0xff00 -> 0xfe, 0x00ff -> 0x01)
        // and the key transparent black (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt
        // "pnggray16", "png"). Wine's libpng path expands it to 64bppRGBA
        // (D3DFMT_A16B16G16R16): Microsoft's behaviour wins.
        for row in rows() {
            for x in 0..width as usize {
                let v = sample(row, x);
                if Some(v) == key16(0) {
                    out.extend_from_slice(&[0, 0]);
                } else {
                    let l = v
                        .wrapping_mul(255)
                        .wrapping_add(32767)
                        .checked_div(65535)
                        .unwrap_or(0) as u8;
                    out.extend_from_slice(&[l, 0xff]);
                }
            }
        }
        wic.format = Some(Id::L8A8);
        wic.pixels = out;
    } else if color == ColorType::Rgba || color == ColorType::GrayscaleAlpha || rgb_trns {
        // 32bppBGRA (8-bit) or 64bppRGBA (16-bit).
        let max = if depth == 16 { 0xffff } else { 0xff };
        for row in rows() {
            for x in 0..width as usize {
                let (r, g, b, a) = match color {
                    ColorType::Rgba => (
                        sample(row, x.wrapping_mul(4)),
                        sample(row, x.wrapping_mul(4).wrapping_add(1)),
                        sample(row, x.wrapping_mul(4).wrapping_add(2)),
                        sample(row, x.wrapping_mul(4).wrapping_add(3)),
                    ),
                    ColorType::GrayscaleAlpha => {
                        let v = sample(row, x.wrapping_mul(2));
                        // provenance-end
                        (v, v, v, sample(row, x.wrapping_mul(2).wrapping_add(1)))
                    }
                    ColorType::Rgb => {
                        let (r, g, b) = (
                            sample(row, x.wrapping_mul(3)),
                            sample(row, x.wrapping_mul(3).wrapping_add(1)),
                            sample(row, x.wrapping_mul(3).wrapping_add(2)),
                        );
                        let key = (key16(0), key16(1), key16(2));
                        let a = if key == (Some(r), Some(g), Some(b)) {
                            0
                        } else {
                            max
                        };
                        (r, g, b, a)
                    }
                    // (Not reached: this branch takes RGBA, grey + alpha and RGB + tRNS; 16-bit
                    // grey + tRNS is the A8L8 branch above.)
                    _ => (0, 0, 0, 0),
                };
                if depth == 16 {
                    for v in [r, g, b, a] {
                        push(&mut out, v);
                    }
                } else {
                    for v in [b, g, r, a] {
                        push(&mut out, v);
                    }
                }
            }
        }
        wic.format = match depth {
            8 => Some(Id::B8G8R8A8),
            16 => Some(Id::R16G16B16A16),
            _ => return Err(E_FAIL),
        };
        wic.pixels = out;
    } else if color == ColorType::Grayscale && trns.is_none() {
        // BlackWhite, 2/4bppGray and 16bppGray have no D3DX format.
        wic.format = match depth {
            8 => Some(Id::L8),
            _ => None,
        };
        for r in rows() {
            out.extend_from_slice(r.get(..width as usize).unwrap_or_default());
        }
        wic.pixels = out;
    } else if color == ColorType::Indexed || color == ColorType::Grayscale {
        // 1/2/4/8bppIndexed, packed as the file is; a grey image with a tRNS key gets a grey
        // ramp palette with the key transparent.
        wic.format = match depth {
            1 => Some(Id::P1),
            2 => Some(Id::P2),
            4 => Some(Id::P4),
            8 => Some(Id::P8),
            _ => return Err(E_FAIL),
        };
        let row_bytes = ((width as usize).wrapping_mul(depth as usize)).div_ceil(8);
        for r in rows() {
            out.extend_from_slice(r.get(..row_bytes).unwrap_or_default());
        }
        wic.pixels = out;
        if color == ColorType::Indexed {
            let p = plte.ok_or(E_FAIL)?;
            let n = p.len().div_euclid(3);
            if n > 256 {
                return Err(E_FAIL);
            }
            let t = trns.unwrap_or_default();
            wic.palette = (0..n)
                .map(|i| {
                    let c = |k: usize| {
                        u32::from(
                            p.get(i.wrapping_mul(3).wrapping_add(k))
                                .copied()
                                .unwrap_or(0),
                        )
                    };
                    let a = u32::from(t.get(i).copied().unwrap_or(0xff));
                    a << 24 | c(0) << 16 | c(1) << 8 | c(2)
                })
                .collect();
        } else {
            let n = 1u32 << depth;
            let key = key16(0).unwrap_or(u32::MAX);
            wic.palette = (0..n)
                .map(|i| {
                    let a: u32 = if i == key { 0 } else { 0xff };
                    let v = i
                        .wrapping_mul(255)
                        .checked_div(n.wrapping_sub(1))
                        .unwrap_or(0);
                    a << 24 | v << 16 | v << 8 | v
                })
                .collect();
        }
    } else {
        // RGB without tRNS: 24bppBGR, or 48bppRGB.
        for row in rows() {
            for x in 0..width as usize {
                let (r, g, b) = (
                    sample(row, x.wrapping_mul(3)),
                    sample(row, x.wrapping_mul(3).wrapping_add(1)),
                    sample(row, x.wrapping_mul(3).wrapping_add(2)),
                );
                let order = if depth == 16 { [r, g, b] } else { [b, g, r] };
                for v in order {
                    push(&mut out, v);
                }
            }
        }
        wic.format = match depth {
            8 => Some(Id::B8G8R8),
            16 => Some(Id::R16G16B16),
            _ => return Err(E_FAIL),
        };
        wic.pixels = out;
    }
    Ok(wic)
}

// ---- JPEG (libjpeg.c over zune-jpeg) ----

/// Wine: dlls/windowscodecs/libjpeg.c jpeg_decoder_initialize and copy_pixels: 8bppGray for a
/// grey JPEG, 24bppBGR for YCbCr/RGB, 32bppCMYK (no D3DX format) for CMYK/YCCK. Header errors
/// are E_FAIL; pixel decoding happens only when asked for (CopyPixels), its errors E_FAIL.
fn jpeg_decode(data: &[u8], decode: bool) -> Result<Wic, u32> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let mut probe = zune_jpeg::JpegDecoder::new(data);
    probe.decode_headers().map_err(|_| E_FAIL)?;
    let info = probe.info().ok_or(E_FAIL)?;
    let input = probe.get_input_colorspace().ok_or(E_FAIL)?;
    let (format, out_cs) = match input {
        ColorSpace::Luma => (Some(Id::L8), ColorSpace::Luma),
        ColorSpace::YCbCr | ColorSpace::RGB => (Some(Id::B8G8R8), ColorSpace::RGB),
        ColorSpace::CMYK | ColorSpace::YCCK => (None, ColorSpace::CMYK),
        _ => return Err(E_FAIL),
    };
    let mut wic = Wic {
        width: u32::from(info.width),
        height: u32::from(info.height),
        format,
        pixels: Vec::new(),
        palette: Vec::new(),
    };
    if decode && format.is_some() {
        let opts = DecoderOptions::default()
            .jpeg_set_out_colorspace(out_cs)
            .set_max_width(usize::from(u16::MAX))
            .set_max_height(usize::from(u16::MAX));
        let mut dec = zune_jpeg::JpegDecoder::new_with_options(data, opts);
        // The output buffer is ours, sized by checked math and allocated fallibly (zune's
        // decode() sizes it with an unwrap that overflows a 32-bit usize, then a vec! that
        // aborts when the host can't give it; issue 981). A progressive file also holds its
        // coefficients (an i16 per sample of each component, in whole 16x16 MCUs) while it
        // decodes. Past a 32-bit process's malloc both fail; Microsoft's d3dx9_27 refuses such
        // a file too (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt: D3DXERR_INVALIDDATA at
        // the API, which our callers answer for any decode failure).
        let pad = |v: u16| u64::from(v).div_ceil(16).saturating_mul(16);
        let out_len = u64::from(info.width)
            .saturating_mul(u64::from(info.height))
            .saturating_mul(out_cs.num_components() as u64);
        let coeffs = if info.sof.is_progressive() {
            pad(info.width)
                .saturating_mul(pad(info.height))
                .saturating_mul(2 * u64::from(info.components))
        } else {
            0
        };
        if out_len.saturating_add(coeffs) > pixel::MAX_ALLOC {
            return Err(pixel::E_OUTOFMEMORY);
        }
        let mut px = pixel::zeroed(out_len)?;
        dec.decode_into(&mut px).map_err(|_| E_FAIL)?;
        if out_cs == ColorSpace::RGB {
            for p in px.chunks_exact_mut(3) {
                p.swap(0, 2);
            }
        }
        wic.pixels = px;
    }
    Ok(wic)
}

// ---- d3dx_image ----

#[derive(Clone, Copy, PartialEq)]
enum Sig {
    Bmp,
    Jpg,
    Png,
    Dds,
    Ppm,
    Hdr,
    Pfm,
    Tiff,
    Gif,
    Wmp,
}

// provenance: wine-data dlls/d3dx9_36/d3dx_helpers.c file_format_signatures (lines 1071-1115) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c file_format_signatures.
fn signature(data: &[u8]) -> Option<Sig> {
    const SIGS: &[(&[u8], Sig)] = &[
        (b"BM", Sig::Bmp),
        (&[0xff, 0xd8], Sig::Jpg),
        (&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a], Sig::Png),
        (b"DDS ", Sig::Dds),
        (b"P3", Sig::Ppm),
        (b"P6", Sig::Ppm),
        (b"#?RADIANCE\n", Sig::Hdr),
        (b"PF", Sig::Pfm),
        (b"Pf", Sig::Pfm),
        (&[b'I', b'I', 0x2a, 0x00], Sig::Tiff),
        (&[b'M', b'M', 0x00, 0x2a], Sig::Tiff),
        (b"GIF87a", Sig::Gif),
        (b"GIF89a", Sig::Gif),
        (&[b'I', b'I', 0xbc, 0x00], Sig::Wmp),
        (&[b'I', b'I', 0xbc, 0x01], Sig::Wmp),
    ];
    SIGS.iter()
        .find(|(s, _)| data.starts_with(s))
        .map(|(_, f)| *f)
}

// provenance: wine-informed dlls/d3dx9_36/d3dx_helpers.c d3dx_initialize_image_from_wic + image_is_argb (lines 1376-1606) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_initialize_image_from_wic and
/// d3dx_image_wic_frame_decode (with image_is_argb for 32bpp BMPs).
fn from_wic(data: &[u8], iff: Iff, info_only: bool) -> Result<Image, u32> {
    let mut wic = match iff {
        Iff::Bmp => {
            // Headers first (Initialize); the pixels (CopyPixels) when asked for, or for
            // image_is_argb's look at a 32bpp BMP, whose failure only means "not ARGB".
            let head = bmp_decode(data, false, false)?;
            if !info_only {
                bmp_decode(data, false, true)?
            } else if head.format == Some(Id::B8G8R8X8) {
                bmp_decode(data, false, true).unwrap_or(head)
            } else {
                head
            }
        }
        Iff::Png => png_decode(data, !info_only)?,
        _ => jpeg_decode(data, !info_only)?,
    };
    // D3DX refuses P2 from a BMP (BMP's decoder maps it to None above) and every format it has
    // no id for.
    let mut format = wic.format.ok_or(D3DXERR_INVALIDDATA)?;
    if format == Id::B8G8R8X8 && iff == Iff::Bmp {
        // image_is_argb: ARGB if and only if a pixel has a non-zero alpha byte.
        let n = (wic.width as usize).saturating_mul(wic.height as usize);
        if wic
            .pixels
            .chunks_exact(4)
            .take(n)
            .any(|p| p.get(3).copied().unwrap_or(0) != 0)
        {
            format = Id::B8G8R8A8;
        }
    }
    let mut img = Image {
        format,
        size: [wic.width, wic.height, 1],
        mip_levels: 1,
        layer_count: 1,
        layer_pitch: 0,
        rtype: Rtype::Texture,
        iff,
        pixels: Vec::new(),
        palette: None,
    };
    if !info_only {
        let (_, slice) = pixel::desc(format).pitch_size(wic.width, wic.height);
        wic.pixels.resize(slice as usize, 0);
        img.pixels = wic.pixels;
        if pixel::desc(format).index() {
            // WICColor (ARGB) as PALETTEENTRY (RGB, alpha in peFlags), the rest 0xff.
            let mut pal: Vec<[u8; 4]> = wic
                .palette
                .iter()
                .take(256)
                .map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, (c >> 24) as u8])
                .collect();
            pal.resize(256, [0xff; 4]);
            img.palette = Some(pal);
        }
    }
    Ok(img)
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_image_init (lines 1845-1906) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_image_init (d3dx9's flags). `info_only`:
/// D3DX_IMAGE_INFO_ONLY, the pixels aren't decoded.
pub(super) fn init(data: &[u8], starting_mip: u32, info_only: bool) -> Result<Image, u32> {
    const D3DERR_INVALIDCALL: u32 = 0x8876_086c;
    if data.is_empty() {
        return Err(D3DERR_INVALIDCALL);
    }
    let Some(sig) = signature(data) else {
        if let Some(bmp) = dib_to_bmp(data) {
            let mut img = init(&bmp, starting_mip, info_only)?;
            img.iff = Iff::Dib;
            return Ok(img);
        }
        // Last resort, TGA.
        return from_tga(data, info_only);
    };
    match sig {
        Sig::Bmp => from_wic(data, Iff::Bmp, info_only),
        Sig::Jpg => from_wic(data, Iff::Jpg, info_only),
        Sig::Png => from_wic(data, Iff::Png, info_only),
        Sig::Dds => from_dds(data, starting_mip, info_only),
        Sig::Ppm | Sig::Hdr | Sig::Pfm => Err(E_NOTIMPL),
        Sig::Tiff | Sig::Gif | Sig::Wmp => {
            faked!(
                "d3dx9",
                "D3DX image files: TIFF, GIF and HD Photo aren't decoded (Wine decodes them through WIC): D3DXERR_INVALIDDATA"
            );
            Err(D3DXERR_INVALIDDATA)
        }
    }
}

impl Image {
    // provenance: wine-port dlls/d3dx9_36/util.c d3dximage_info_from_d3dx_image (lines 204-243) (LGPL-2.1-or-later)
    /// Wine: dlls/d3dx9_36/util.c d3dximage_info_from_d3dx_image (None: Wine's FALSE).
    pub fn info(&self) -> Option<Info> {
        let format = match self.format {
            Id::P1 | Id::P2 | Id::P4 => 41, // D3DFMT_P8
            Id::R16G16B16 => 36,            // D3DFMT_A16B16G16R16
            Id::B8G8R8 if matches!(self.iff, Iff::Png | Iff::Jpg) => 22, // D3DFMT_X8R8G8B8
            f => pixel::to_d3dformat(f)?,
        };
        Some([
            self.size[0],
            self.size[1],
            self.size[2],
            self.mip_levels,
            format,
            self.rtype as u32,
            self.iff as u32,
        ])
    }

    // provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_image_get_pixels (lines 1914-1955) (LGPL-2.1-or-later)
    /// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_image_get_pixels: `layer`'s level `mip`, as
    /// pixels spanning the whole level (E_FAIL past the image's levels or layers).
    pub fn pixels(&self, layer: u32, mip: u32) -> Result<Px, u32> {
        if mip >= self.mip_levels || layer >= self.layer_count {
            return Err(E_FAIL);
        }
        let d = pixel::desc(self.format);
        let mut size = self.size;
        let mut at = 0u64;
        let (mut row, mut slice) = (0, 0);
        for i in 0..self.mip_levels {
            (row, slice) = d.pitch_size(size[0], size[1]);
            if i == mip {
                break;
            }
            at = at.saturating_add(u64::from(slice.wrapping_mul(size[2])));
            size = next_mip(size);
        }
        at = at.saturating_add(u64::from(layer).saturating_mul(u64::from(self.layer_pitch)));
        // Each level's size wraps in 32 bits, as from_dds checked it (layer_size_levels:
        // Microsoft's per-level wrap), and the sum is taken in 64 bits; the level is
        // allocated fallibly: one past what the file held reads as zeros, one past a 32-bit
        // malloc is E_OUTOFMEMORY, not a panic (issue 982).
        let len = u64::from(slice.wrapping_mul(size[2]));
        let mut buf = pixel::zeroed(len)?;
        let src = usize::try_from(at)
            .ok()
            .and_then(|at| self.pixels.get(at..))
            .unwrap_or_default();
        for (d, s) in buf.iter_mut().zip(src) {
            *d = *s;
        }
        Ok(Px {
            buf,
            off: 0,
            row_pitch: row,
            slice_pitch: slice,
            palette: self.palette.clone(),
            size,
            rect: [0, 0, size[0] as i32, size[1] as i32],
        })
    }
}
