// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c dlls/d3dx9_36/util.c (LGPL-2.1-or-later)
// A port of Wine's pixel formats and loader. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/d3dx_helpers.c:
//   Copyright 2025 Connor McAdams for CodeWeavers
// Wine 12.0-rc1 dlls/d3dx9_36/util.c:
//   Copyright (C) 2009 Tony Wasserka
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! D3DX's pixel formats and its pixel loader, ported from Wine (dlls/d3dx9_36/d3dx_helpers.c,
//! util.c): the format table, d3dx_pixels_init, d3dx_load_pixels_from_pixels (copy, convert,
//! point and box filters, colour keys, premultiplied alpha and sRGB flags, DXT decoding and
//! encoding through dxt.rs) with the same integer and f32 operations.
//!
//! Pixels live in host buffers here (`Px`): surface.rs copies the guest's bytes in and the
//! result back. The table holds the formats a D3DFORMAT names (util.c
//! d3dx_pixel_format_id_from_d3dformat) and the internal ones image files decode to (P1/P2/P4,
//! R16G16B16: image.rs). Wine's DXGI-only formats (BC4/BC5, R8, R16, ...) can't reach d3dx9:
//! a DDS file of one fails d3dximage_info_from_d3dx_image (D3DXERR_INVALIDDATA) before any
//! pixel is read, which image.rs answers the same way, so their paths aren't ported.

use super::dxt;
use super::math::float_32_to_16;

pub(super) const E_NOTIMPL: u32 = 0x8000_4001;
pub(super) const E_OUTOFMEMORY: u32 = 0x8007_000e;

/// The largest block a 32-bit process's malloc could return (Wine runs the program's d3dx9 in
/// one): an image buffer past it fails with E_OUTOFMEMORY there, and so here, before the host
/// is asked for it.
pub(super) const MAX_ALLOC: u64 = 0x7fff_0000;

/// A zeroed host buffer of `len` bytes for an image Wine would malloc/calloc: E_OUTOFMEMORY
/// past MAX_ALLOC or when the host can't provide it (no panic, no abort).
pub(super) fn zeroed(len: u64) -> Result<Vec<u8>, u32> {
    if len > MAX_ALLOC {
        return Err(E_OUTOFMEMORY);
    }
    let n = usize::try_from(len).map_err(|_| E_OUTOFMEMORY)?;
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| E_OUTOFMEMORY)?;
    v.resize(n, 0);
    Ok(v)
}

pub(super) const D3DX_FILTER_NONE: u32 = 1;
pub(super) const D3DX_FILTER_POINT: u32 = 2;
pub(super) const D3DX_FILTER_LINEAR: u32 = 3;
pub(super) const D3DX_FILTER_TRIANGLE: u32 = 4;
pub(super) const D3DX_FILTER_BOX: u32 = 5;
pub(super) const D3DX_FILTER_DITHER: u32 = 0x0008_0000;
const D3DX_FILTER_SRGB_IN: u32 = 0x0020_0000;
const D3DX_FILTER_SRGB: u32 = 0x0060_0000;
/// Wine's own flags (premultiplied alpha in and out), set for DXT2/DXT4.
const D3DX_FILTER_PMA_IN: u32 = 0x0080_0000;
const D3DX_FILTER_PMA_OUT: u32 = 0x0100_0000;
const D3DX_FILTER_PMA: u32 = 0x0180_0000;
const D3DX_FILTER_INVALID_BITS: u32 = 0xff80_fff8;

const CONV_PM_ALPHA_IN: u32 = 1;
const CONV_PM_ALPHA_OUT: u32 = 2;
const CONV_SRGB_IN: u32 = 4;
const CONV_SRGB_OUT: u32 = 8;

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_validate_filter: D3DERR_INVALIDCALL for unknown bits or a filter
/// type outside NONE..BOX.
pub(super) fn validate_filter(filter: u32) -> bool {
    filter & D3DX_FILTER_INVALID_BITS == 0 && filter & 7 != 0 && filter & 7 <= D3DX_FILTER_BOX
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_conv_flags_from_filter (both IN and OUT of a pair: neither).
fn conv_flags(filter: u32) -> u32 {
    let mut flags = 0;
    if filter & D3DX_FILTER_PMA != 0 && filter & D3DX_FILTER_PMA != D3DX_FILTER_PMA {
        flags |= if filter & D3DX_FILTER_PMA_IN != 0 {
            CONV_PM_ALPHA_IN
        } else {
            CONV_PM_ALPHA_OUT
        };
    }
    if filter & D3DX_FILTER_SRGB != 0 && filter & D3DX_FILTER_SRGB != D3DX_FILTER_SRGB {
        flags |= if filter & D3DX_FILTER_SRGB_IN != 0 {
            CONV_SRGB_IN
        } else {
            CONV_SRGB_OUT
        };
    }
    flags
}

/// A channel's component type (Wine's enum component_type).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Ct {
    Empty,
    Unorm,
    Snorm,
    Float,
    Luma,
    Index,
    Shilo,
}

const FMT_DXT: u32 = 1;
const FMT_PACKED: u32 = 2;
const FMT_INTERNAL: u32 = 4;
const FMT_PM_ALPHA: u32 = 0x10;

/// Wine's enum d3dx_pixel_format_id, the formats a D3DFORMAT names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Id {
    B8G8R8,
    B8G8R8A8,
    B8G8R8X8,
    R8G8B8A8,
    R8G8B8X8,
    B5G6R5,
    B5G5R5X1,
    B5G5R5A1,
    B2G3R3,
    B2G3R3A8,
    B4G4R4A4,
    B4G4R4X4,
    B10G10R10A2,
    R10G10B10A2,
    R16G16B16A16,
    R16G16,
    A8,
    L8A8,
    L4A4,
    L8,
    L16,
    Dxt1,
    Dxt2,
    Dxt3,
    Dxt4,
    Dxt5,
    R16F,
    R16G16F,
    R16G16B16A16F,
    R32F,
    R32G32F,
    R32G32B32A32F,
    P8,
    P8A8,
    U8V8W8Q8,
    U16V16W16Q16,
    U8V8,
    U8V8Cx,
    U16V16,
    U8V8L8X8,
    U10V10W10A2,
    R8G8B8G8,
    G8R8G8B8,
    Uyvy,
    Yuy2,
    // Wine's FMT_FLAG_INTERNAL formats: what WIC decodes some files to.
    R16G16B16,
    P1,
    P2,
    P4,
}

/// Wine's struct pixel_format_desc: bits and shifts are alpha, red, green, blue.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Desc {
    pub id: Id,
    pub bits: [u8; 4],
    pub shift: [u8; 4],
    pub bpp: u32,
    pub bw: u32,
    pub bh: u32,
    pub block_bytes: u32,
    pub a: Ct,
    pub rgb: Ct,
    pub flags: u32,
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c formats[] (the D3DFORMAT ones).
pub(super) fn desc(id: Id) -> Desc {
    use Ct::*;
    use Id::*;
    #[rustfmt::skip]
    let (bits, shift, bpp, bw, bh, bb, a, rgb, flags): ([u8; 4], [u8; 4], u32, u32, u32, u32, Ct, Ct, u32) = match id {
        B8G8R8 =>        ([0, 8, 8, 8],     [0, 16, 8, 0],    3, 1, 1, 3, Empty, Unorm, 0),
        B8G8R8A8 =>      ([8, 8, 8, 8],     [24, 16, 8, 0],   4, 1, 1, 4, Unorm, Unorm, 0),
        B8G8R8X8 =>      ([0, 8, 8, 8],     [0, 16, 8, 0],    4, 1, 1, 4, Empty, Unorm, 0),
        R8G8B8A8 =>      ([8, 8, 8, 8],     [24, 0, 8, 16],   4, 1, 1, 4, Unorm, Unorm, 0),
        R8G8B8X8 =>      ([0, 8, 8, 8],     [0, 0, 8, 16],    4, 1, 1, 4, Empty, Unorm, 0),
        B5G6R5 =>        ([0, 5, 6, 5],     [0, 11, 5, 0],    2, 1, 1, 2, Empty, Unorm, 0),
        B5G5R5X1 =>      ([0, 5, 5, 5],     [0, 10, 5, 0],    2, 1, 1, 2, Empty, Unorm, 0),
        B5G5R5A1 =>      ([1, 5, 5, 5],     [15, 10, 5, 0],   2, 1, 1, 2, Unorm, Unorm, 0),
        B2G3R3 =>        ([0, 3, 3, 2],     [0, 5, 2, 0],     1, 1, 1, 1, Empty, Unorm, 0),
        B2G3R3A8 =>      ([8, 3, 3, 2],     [8, 5, 2, 0],     2, 1, 1, 2, Unorm, Unorm, 0),
        B4G4R4A4 =>      ([4, 4, 4, 4],     [12, 8, 4, 0],    2, 1, 1, 2, Unorm, Unorm, 0),
        B4G4R4X4 =>      ([0, 4, 4, 4],     [0, 8, 4, 0],     2, 1, 1, 2, Empty, Unorm, 0),
        B10G10R10A2 =>   ([2, 10, 10, 10],  [30, 20, 10, 0],  4, 1, 1, 4, Unorm, Unorm, 0),
        R10G10B10A2 =>   ([2, 10, 10, 10],  [30, 0, 10, 20],  4, 1, 1, 4, Unorm, Unorm, 0),
        R16G16B16A16 =>  ([16, 16, 16, 16], [48, 0, 16, 32],  8, 1, 1, 8, Unorm, Unorm, 0),
        R16G16 =>        ([0, 16, 16, 0],   [0, 0, 16, 0],    4, 1, 1, 4, Empty, Unorm, 0),
        A8 =>            ([8, 0, 0, 0],     [0, 0, 0, 0],     1, 1, 1, 1, Unorm, Empty, 0),
        L8A8 =>          ([8, 8, 0, 0],     [8, 0, 0, 0],     2, 1, 1, 2, Unorm, Luma, 0),
        L4A4 =>          ([4, 4, 0, 0],     [4, 0, 0, 0],     1, 1, 1, 1, Unorm, Luma, 0),
        L8 =>            ([0, 8, 0, 0],     [0, 0, 0, 0],     1, 1, 1, 1, Empty, Luma, 0),
        L16 =>           ([0, 16, 0, 0],    [0, 0, 0, 0],     2, 1, 1, 2, Empty, Luma, 0),
        Dxt1 =>          ([0; 4],           [0; 4],           1, 4, 4, 8, Unorm, Unorm, FMT_DXT),
        Dxt2 =>          ([0; 4],           [0; 4],           1, 4, 4, 16, Unorm, Unorm, FMT_DXT | FMT_PM_ALPHA),
        Dxt3 =>          ([0; 4],           [0; 4],           1, 4, 4, 16, Unorm, Unorm, FMT_DXT),
        Dxt4 =>          ([0; 4],           [0; 4],           1, 4, 4, 16, Unorm, Unorm, FMT_DXT | FMT_PM_ALPHA),
        Dxt5 =>          ([0; 4],           [0; 4],           1, 4, 4, 16, Unorm, Unorm, FMT_DXT),
        R16F =>          ([0, 16, 0, 0],    [0, 0, 0, 0],     2, 1, 1, 2, Empty, Float, 0),
        R16G16F =>       ([0, 16, 16, 0],   [0, 0, 16, 0],    4, 1, 1, 4, Empty, Float, 0),
        R16G16B16A16F => ([16, 16, 16, 16], [48, 0, 16, 32],  8, 1, 1, 8, Float, Float, 0),
        R32F =>          ([0, 32, 0, 0],    [0, 0, 0, 0],     4, 1, 1, 4, Empty, Float, 0),
        R32G32F =>       ([0, 32, 32, 0],   [0, 0, 32, 0],    8, 1, 1, 8, Empty, Float, 0),
        R32G32B32A32F => ([32, 32, 32, 32], [96, 0, 32, 64], 16, 1, 1, 16, Float, Float, 0),
        P8 =>            ([8, 8, 8, 8],     [0, 0, 0, 0],     1, 1, 1, 1, Index, Index, 0),
        P8A8 =>          ([8, 8, 8, 8],     [8, 0, 0, 0],     2, 1, 1, 2, Unorm, Index, 0),
        U8V8W8Q8 =>      ([8, 8, 8, 8],     [24, 0, 8, 16],   4, 1, 1, 4, Snorm, Snorm, 0),
        U16V16W16Q16 =>  ([16, 16, 16, 16], [48, 0, 16, 32],  8, 1, 1, 8, Snorm, Snorm, 0),
        U8V8 =>          ([0, 8, 8, 0],     [0, 0, 8, 0],     2, 1, 1, 2, Empty, Snorm, 0),
        U8V8Cx =>        ([0, 8, 8, 0],     [0, 0, 8, 0],     2, 1, 1, 2, Empty, Shilo, 0),
        U16V16 =>        ([0, 16, 16, 0],   [0, 0, 16, 0],    4, 1, 1, 4, Empty, Snorm, 0),
        U8V8L8X8 =>      ([8, 8, 8, 0],     [16, 0, 8, 0],    4, 1, 1, 4, Unorm, Snorm, 0),
        U10V10W10A2 =>   ([2, 10, 10, 10],  [30, 0, 10, 20],  4, 1, 1, 4, Unorm, Snorm, 0),
        R8G8B8G8 =>      ([0; 4],           [0; 4],           1, 2, 1, 4, Empty, Unorm, FMT_PACKED),
        G8R8G8B8 =>      ([0; 4],           [0; 4],           1, 2, 1, 4, Empty, Unorm, FMT_PACKED),
        Uyvy =>          ([0; 4],           [0; 4],           1, 2, 1, 4, Empty, Unorm, FMT_PACKED),
        Yuy2 =>          ([0; 4],           [0; 4],           1, 2, 1, 4, Empty, Unorm, FMT_PACKED),
        R16G16B16 =>     ([0, 16, 16, 16],  [0, 0, 16, 32],   6, 1, 1, 6, Empty, Unorm, FMT_INTERNAL),
        P1 =>            ([8, 8, 8, 8],     [0; 4],           1, 8, 1, 1, Index, Index, FMT_INTERNAL),
        P2 =>            ([8, 8, 8, 8],     [0; 4],           1, 4, 1, 1, Index, Index, FMT_INTERNAL),
        P4 =>            ([8, 8, 8, 8],     [0; 4],           1, 2, 1, 1, Index, Index, FMT_INTERNAL),
    };
    Desc {
        id,
        bits,
        shift,
        bpp,
        bw,
        bh,
        block_bytes: bb,
        a,
        rgb,
        flags,
    }
}

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

/// Wine: dlls/d3dx9_36/util.c d3dx_pixel_format_id_from_d3dformat (None: D3DX_PIXEL_FORMAT_COUNT, unknown).
pub(super) fn from_d3dformat(format: u32) -> Option<Id> {
    use Id::*;
    Some(match format {
        20 => B8G8R8,
        21 => B8G8R8A8,
        22 => B8G8R8X8,
        32 => R8G8B8A8,
        33 => R8G8B8X8,
        23 => B5G6R5,
        24 => B5G5R5X1,
        25 => B5G5R5A1,
        27 => B2G3R3,
        29 => B2G3R3A8,
        26 => B4G4R4A4,
        30 => B4G4R4X4,
        35 => B10G10R10A2,
        31 => R10G10B10A2,
        36 => R16G16B16A16,
        34 => R16G16,
        28 => A8,
        51 => L8A8,
        52 => L4A4,
        50 => L8,
        81 => L16,
        f if f == fourcc(b"DXT1") => Dxt1,
        f if f == fourcc(b"DXT2") => Dxt2,
        f if f == fourcc(b"DXT3") => Dxt3,
        f if f == fourcc(b"DXT4") => Dxt4,
        f if f == fourcc(b"DXT5") => Dxt5,
        111 => R16F,
        112 => R16G16F,
        113 => R16G16B16A16F,
        114 => R32F,
        115 => R32G32F,
        116 => R32G32B32A32F,
        41 => P8,
        40 => P8A8,
        63 => U8V8W8Q8,
        60 => U8V8,
        117 => U8V8Cx,
        64 => U16V16,
        62 => U8V8L8X8,
        67 => U10V10W10A2,
        110 => U16V16W16Q16,
        f if f == fourcc(b"RGBG") => R8G8B8G8,
        f if f == fourcc(b"GRGB") => G8R8G8B8,
        f if f == fourcc(b"UYVY") => Uyvy,
        f if f == fourcc(b"YUY2") => Yuy2,
        _ => return None,
    })
}

/// Wine: dlls/d3dx9_36/util.c d3dformat_from_d3dx_pixel_format_id (None: D3DFMT_UNKNOWN, the
/// internal formats).
pub(super) fn to_d3dformat(id: Id) -> Option<u32> {
    D3DFORMATS.iter().find(|(_, i)| *i == id).map(|(f, _)| *f)
}

/// Every D3DFORMAT from_d3dformat knows, for the way back.
const D3DFORMATS: &[(u32, Id)] = &[
    (20, Id::B8G8R8),
    (21, Id::B8G8R8A8),
    (22, Id::B8G8R8X8),
    (32, Id::R8G8B8A8),
    (33, Id::R8G8B8X8),
    (23, Id::B5G6R5),
    (24, Id::B5G5R5X1),
    (25, Id::B5G5R5A1),
    (27, Id::B2G3R3),
    (29, Id::B2G3R3A8),
    (26, Id::B4G4R4A4),
    (30, Id::B4G4R4X4),
    (35, Id::B10G10R10A2),
    (31, Id::R10G10B10A2),
    (36, Id::R16G16B16A16),
    (34, Id::R16G16),
    (28, Id::A8),
    (51, Id::L8A8),
    (52, Id::L4A4),
    (50, Id::L8),
    (81, Id::L16),
    (fourcc(b"DXT1"), Id::Dxt1),
    (fourcc(b"DXT2"), Id::Dxt2),
    (fourcc(b"DXT3"), Id::Dxt3),
    (fourcc(b"DXT4"), Id::Dxt4),
    (fourcc(b"DXT5"), Id::Dxt5),
    (111, Id::R16F),
    (112, Id::R16G16F),
    (113, Id::R16G16B16A16F),
    (114, Id::R32F),
    (115, Id::R32G32F),
    (116, Id::R32G32B32A32F),
    (41, Id::P8),
    (40, Id::P8A8),
    (63, Id::U8V8W8Q8),
    (60, Id::U8V8),
    (117, Id::U8V8Cx),
    (64, Id::U16V16),
    (62, Id::U8V8L8X8),
    (67, Id::U10V10W10A2),
    (110, Id::U16V16W16Q16),
    (fourcc(b"RGBG"), Id::R8G8B8G8),
    (fourcc(b"GRGB"), Id::G8R8G8B8),
    (fourcc(b"UYVY"), Id::Uyvy),
    (fourcc(b"YUY2"), Id::Yuy2),
];

/// Every format of the table, in Wine's formats[] order (get_format_info_idx), for
/// check_texture_requirements' fallback search.
pub(super) const ALL: &[Id] = &[
    Id::B8G8R8,
    Id::B8G8R8A8,
    Id::B8G8R8X8,
    Id::R8G8B8A8,
    Id::R8G8B8X8,
    Id::B5G6R5,
    Id::B5G5R5X1,
    Id::B5G5R5A1,
    Id::B2G3R3,
    Id::B2G3R3A8,
    Id::B4G4R4A4,
    Id::B4G4R4X4,
    Id::B10G10R10A2,
    Id::R10G10B10A2,
    Id::R16G16B16,
    Id::R16G16B16A16,
    Id::R16G16,
    Id::A8,
    Id::L8A8,
    Id::L4A4,
    Id::L8,
    Id::L16,
    Id::Dxt1,
    Id::Dxt2,
    Id::Dxt3,
    Id::Dxt4,
    Id::Dxt5,
    Id::R16F,
    Id::R16G16F,
    Id::R16G16B16A16F,
    Id::R32F,
    Id::R32G32F,
    Id::R32G32B32A32F,
    Id::P1,
    Id::P2,
    Id::P4,
    Id::P8,
    Id::P8A8,
    Id::U8V8W8Q8,
    Id::U16V16W16Q16,
    Id::U8V8,
    Id::U8V8Cx,
    Id::U16V16,
    Id::U8V8L8X8,
    Id::U10V10W10A2,
    Id::R8G8B8G8,
    Id::G8R8G8B8,
    Id::Uyvy,
    Id::Yuy2,
];

impl Desc {
    pub fn compressed(&self) -> bool {
        self.flags & FMT_DXT != 0
    }
    pub fn packed(&self) -> bool {
        self.flags & FMT_PACKED != 0
    }
    pub fn index(&self) -> bool {
        self.a == Ct::Index || self.rgb == Ct::Index
    }
    /// is_conversion_from_supported.
    pub fn conv_from(&self) -> bool {
        !self.packed()
    }
    /// is_conversion_to_supported.
    pub fn conv_to(&self) -> bool {
        !self.index() && !self.packed() && self.rgb != Ct::Shilo
    }
    /// The DXT kind (1-5) for dxt.rs.
    fn dxt(&self) -> u32 {
        match self.id {
            Id::Dxt1 => 1,
            Id::Dxt2 => 2,
            Id::Dxt3 => 3,
            Id::Dxt4 => 4,
            _ => 5,
        }
    }
    /// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_calculate_pixels_size: (row pitch, slice size) of width x height.
    pub fn pitch_size(&self, w: u32, h: u32) -> (u32, u32) {
        if self.bw != 1 || self.bh != 1 {
            let pitch = self
                .block_bytes
                .wrapping_mul(div(w.wrapping_add(self.bw.wrapping_sub(1)), self.bw).max(1));
            let rows = div(h.wrapping_add(self.bh.wrapping_sub(1)), self.bh).max(1);
            (pitch, pitch.wrapping_mul(rows))
        } else {
            let pitch = w.wrapping_mul(self.bpp);
            (pitch, pitch.wrapping_mul(h))
        }
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c format_types_match.
pub(super) fn types_match(src: &Desc, dst: &Desc) -> bool {
    if src.a != Ct::Empty && dst.a != Ct::Empty && src.a != dst.a {
        return false;
    }
    if src.rgb != Ct::Empty && dst.rgb != Ct::Empty && src.rgb != dst.rgb {
        return false;
    }
    if src.flags != dst.flags {
        return false;
    }
    src.rgb == dst.rgb || src.a == dst.a
}

fn div(a: u32, b: u32) -> u32 {
    a.checked_div(b).unwrap_or(0)
}

fn at<T: Copy + Default, const N: usize>(a: &[T; N], i: usize) -> T {
    a.get(i).copied().unwrap_or_default()
}

/// Pixels in a host buffer (Wine's struct d3dx_pixels): `off` is where the pixels start.
#[derive(Clone, Debug, Default)]
pub(super) struct Px {
    pub buf: Vec<u8>,
    pub off: usize,
    pub row_pitch: u32,
    pub slice_pitch: u32,
    /// PALETTEENTRY[256]: peRed, peGreen, peBlue, peFlags.
    pub palette: Option<Vec<[u8; 4]>>,
    pub size: [u32; 3],
    /// unaligned_rect: left, top, right, bottom.
    pub rect: [i32; 4],
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_pixels_init: where the pixels start (bytes from `data`) and their geometry. A
/// compressed format starts at the block holding (left, top), its unaligned rect relative to
/// that block. (left, top...) are uint32 in Wine; a negative RECT wraps the same way.
pub(super) fn pixels_init(
    d: &Desc,
    row_pitch: u32,
    slice_pitch: u32,
    palette: Option<Vec<[u8; 4]>>,
    [left, top, right, bottom, front, back]: [u32; 6],
) -> (u32, Px) {
    let offset = front
        .wrapping_mul(slice_pitch)
        .wrapping_add(div(top, d.bh).wrapping_mul(row_pitch))
        .wrapping_add(div(left, d.bw).wrapping_mul(d.block_bytes));
    let rect = if d.compressed() {
        let la = left & !(d.bw.wrapping_sub(1));
        let ta = top & !(d.bh.wrapping_sub(1));
        [
            left.wrapping_sub(la) as i32,
            top.wrapping_sub(ta) as i32,
            right.wrapping_sub(la) as i32,
            bottom.wrapping_sub(ta) as i32,
        ]
    } else {
        [
            0,
            0,
            right.wrapping_sub(left) as i32,
            bottom.wrapping_sub(top) as i32,
        ]
    };
    let slice_pitch = if slice_pitch == 0 {
        row_pitch.wrapping_mul(bottom.wrapping_sub(top))
    } else {
        slice_pitch
    };
    let px = Px {
        buf: Vec::new(),
        off: 0,
        row_pitch,
        slice_pitch,
        palette,
        size: [
            right.wrapping_sub(left),
            bottom.wrapping_sub(top),
            back.wrapping_sub(front),
        ],
        rect,
    };
    (offset, px)
}

impl Px {
    /// The bytes from `off` the pixels span: every block row of every slice.
    pub fn span(&self, d: &Desc) -> usize {
        let w = self.size[0].max(self.rect[2].max(0) as u32);
        let h = self.size[1].max(self.rect[3].max(0) as u32);
        let cols = div(w.wrapping_add(d.bw.wrapping_sub(1)), d.bw);
        let rows = div(h.wrapping_add(d.bh.wrapping_sub(1)), d.bh);
        if cols == 0 || rows == 0 || self.size[2] == 0 {
            return 0;
        }
        let last_row = u64::from(self.size[2].wrapping_sub(1))
            .saturating_mul(u64::from(self.slice_pitch))
            .saturating_add(
                u64::from(rows.wrapping_sub(1)).saturating_mul(u64::from(self.row_pitch)),
            );
        let end = last_row.saturating_add(u64::from(cols).saturating_mul(u64::from(d.block_bytes)));
        usize::try_from(end).unwrap_or(usize::MAX)
    }

    fn pos(&self, x: u32, y: u32, z: u32, bpp: u32) -> usize {
        let rel = u64::from(z)
            .saturating_mul(u64::from(self.slice_pitch))
            .saturating_add(u64::from(y).saturating_mul(u64::from(self.row_pitch)))
            .saturating_add(u64::from(x).saturating_mul(u64::from(bpp)));
        self.off
            .saturating_add(usize::try_from(rel).unwrap_or(usize::MAX))
    }

    fn read(&self, pos: usize, n: u32) -> [u8; 16] {
        let mut out = [0u8; 16];
        if let Some(src) = self.buf.get(pos..) {
            for (o, s) in out.iter_mut().zip(src).take(n as usize) {
                *o = *s;
            }
        }
        out
    }

    fn write(&mut self, pos: usize, bytes: &[u8]) {
        if let Some(dst) = self.buf.get_mut(pos..) {
            for (d, s) in dst.iter_mut().zip(bytes) {
                *d = *s;
            }
        }
    }

    fn fill(&mut self, pos: usize, n: usize) {
        if let Some(dst) = self.buf.get_mut(pos..) {
            for d in dst.iter_mut().take(n) {
                *d = 0;
            }
        }
    }
}

/// Wine's struct d3dx_color: (x, y, z, w) = (r, g, b, a) and the ranges they came from.
#[derive(Clone, Copy, Debug, Default)]
struct Color {
    v: [f32; 4],
    rgb_unorm: bool,
    rgb_snorm: bool,
    a_unorm: bool,
    a_snorm: bool,
}

fn range(t: Ct) -> (bool, bool) {
    match t {
        Ct::Snorm | Ct::Shilo => (false, true),
        Ct::Luma | Ct::Index | Ct::Unorm => (true, false),
        Ct::Empty | Ct::Float => (false, false),
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c float_16_to_32 (native's: exponent 31 is a number, not inf/NaN).
pub(super) fn float_16_to_32(v: u16) -> f32 {
    let s = v & 0x8000;
    let e = (v & 0x7c00) >> 10;
    let m = v & 0x3ff;
    let sgn = if s != 0 { -1.0f32 } else { 1.0f32 };
    if e == 0 {
        if m == 0 {
            sgn * 0.0
        } else {
            sgn * libm::powf(2.0, -14.0) * (f32::from(m) / 1024.0)
        }
    } else {
        sgn * libm::powf(2.0, f32::from(e) - 15.0) * (1.0 + f32::from(m) / 1024.0)
    }
}

/// component_offsets: channel c (alpha, red, green, blue) is v[3], v[0], v[1], v[2].
const OFFSETS: [usize; 4] = [3, 0, 1, 2];

/// Wine: dlls/d3dx9_36/d3dx_helpers.c format_to_d3dx_color.
fn to_color(f: &Desc, src: &[u8; 16], palette: Option<&[[u8; 4]]>) -> Color {
    let (rgb_unorm, rgb_snorm) = range(f.rgb);
    let (a_unorm, a_snorm) = range(f.a);
    let mut c = Color {
        v: [0.0; 4],
        rgb_unorm,
        rgb_snorm,
        a_unorm,
        a_snorm,
    };
    for ch in 0..4usize {
        let ctype = if ch == 0 { f.a } else { f.rgb };
        let o = at(&OFFSETS, ch);
        let bits = u32::from(at(&f.bits, ch));
        let shift = u32::from(at(&f.shift, ch));
        let value = if bits != 0 {
            let mask = u32::MAX >> (32u32.wrapping_sub(bits) & 31);
            let n = ((shift & 7).wrapping_add(bits).wrapping_add(7) >> 3).min(4);
            let mut tmp: u32 = 0;
            for i in 0..n {
                let b = at(src, (shift >> 3).wrapping_add(i) as usize);
                tmp |= u32::from(b) << (i.wrapping_mul(8) & 31);
            }
            tmp = (tmp >> (shift & 7)) & mask;
            match ctype {
                Ct::Float => {
                    if bits == 16 {
                        float_16_to_32(tmp as u16)
                    } else {
                        f32::from_bits(tmp)
                    }
                }
                Ct::Index => {
                    let entry = palette
                        .and_then(|p| p.get(tmp as usize))
                        .copied()
                        .unwrap_or_default();
                    f32::from(at(&entry, o)) / 255.0
                }
                Ct::Luma | Ct::Unorm => tmp as f32 / mask as f32,
                Ct::Shilo | Ct::Snorm => {
                    let sign_bit = 1u32 << (bits.wrapping_sub(1) & 31);
                    let mut ext = if tmp & sign_bit != 0 {
                        tmp | !(sign_bit.wrapping_sub(1))
                    } else {
                        tmp
                    };
                    if tmp == sign_bit {
                        ext |= 1;
                    }
                    (ext as i32) as f32 / sign_bit.wrapping_sub(1) as f32
                }
                Ct::Empty => continue,
            }
        } else if ctype == Ct::Luma {
            c.v[0]
        } else if ctype == Ct::Shilo {
            let cx = 1.0f32 - c.v[0] * c.v[0] - c.v[1] * c.v[1];
            if cx <= 0.0 || cx > 1.0 {
                0.0
            } else {
                libm::sqrtf(cx)
            }
        } else {
            1.0
        };
        if let Some(slot) = c.v.get_mut(o) {
            *slot = value;
        }
    }
    c
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_clamp (NaN is the maximum).
fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_nan() {
        return hi;
    }
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// C's float to DWORD conversion as Wine's x86 builds do it (truncation through a 64-bit
/// integer, so a negative value wraps).
fn f2u(v: f32) -> u32 {
    (v as i64) as u32
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c format_from_d3dx_color.
fn from_color(f: &Desc, c: &Color) -> [u8; 16] {
    let mut dst = [0u8; 16];
    for ch in 0..4usize {
        let ctype = if ch == 0 { f.a } else { f.rgb };
        let comp = at(&c.v, at(&OFFSETS, ch));
        let (unorm, snorm) = if ch == 0 {
            (c.a_unorm, c.a_snorm)
        } else {
            (c.rgb_unorm, c.rgb_snorm)
        };
        let bits = u32::from(at(&f.bits, ch));
        let shift = u32::from(at(&f.shift, ch));
        if bits == 0 {
            continue;
        }
        let mask32 = u32::MAX >> (32u32.wrapping_sub(bits) & 31);
        let max = (1u32 << (bits & 31)).wrapping_sub(1) as f32;
        let v: u32 = match ctype {
            Ct::Float => {
                if bits == 16 {
                    u32::from(float_32_to_16(comp))
                } else {
                    comp.to_bits()
                }
            }
            Ct::Luma => {
                let mut val = c.v[0] * 0.2125 + c.v[1] * 0.7154 + c.v[2] * 0.0721;
                if snorm {
                    val = (val + 1.0) / 2.0;
                }
                f2u(clamp(val, 0.0, 1.0) * max + 0.5)
            }
            Ct::Unorm => {
                let mut val = comp;
                if snorm {
                    val = (val + 1.0) / 2.0;
                }
                f2u(clamp(val, 0.0, 1.0) * max + 0.5)
            }
            Ct::Snorm => {
                let max_value = (1u32 << (bits.wrapping_sub(1) & 31)).wrapping_sub(1) as f32;
                let mut val = comp;
                if unorm {
                    val = (val * 2.0) - 1.0;
                }
                f2u(clamp(val, -1.0, 1.0) * max_value + 0.5)
            }
            // Wine asserts: never a destination.
            Ct::Index | Ct::Shilo | Ct::Empty => 0,
        };
        let mut i = (shift >> 3) << 3;
        while i < shift.wrapping_add(bits) {
            let byte = if shift > i {
                let s = shift.wrapping_sub(i) & 31;
                (v << s) & (mask32 << s)
            } else {
                let s = i.wrapping_sub(shift) & 31;
                (v >> s) & (mask32 >> s)
            };
            if let Some(d) = dst.get_mut((i >> 3) as usize) {
                *d |= byte as u8;
            }
            i = i.wrapping_add(8);
        }
    }
    dst
}

/// Wine's struct argb_conversion_info.
struct ArgbInfo {
    src: Desc,
    dst: Desc,
    srcshift: [u32; 4],
    destshift: [u32; 4],
    srcmask: [u32; 4],
    process: [bool; 4],
    channelmask: u32,
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c init_argb_conversion_info.
fn argb_info(src: &Desc, dst: &Desc) -> ArgbInfo {
    let mut info = ArgbInfo {
        src: *src,
        dst: *dst,
        srcshift: [0; 4],
        destshift: [0; 4],
        srcmask: [0; 4],
        process: [false; 4],
        channelmask: 0,
    };
    for i in 0..4usize {
        let sb = u32::from(at(&src.bits, i));
        let db = u32::from(at(&dst.bits, i));
        let ss = u32::from(at(&src.shift, i));
        let ds = u32::from(at(&dst.shift, i));
        let srcshift = ss.wrapping_add(sb.saturating_sub(db));
        let destshift = ds.wrapping_add(db.saturating_sub(sb));
        // (1 << 32) on x86 is 1 << 0: a 32-bit channel's mask is 0, as in Wine.
        let srcmask = 1u32.wrapping_shl(sb).wrapping_sub(1).wrapping_shl(ss);
        let destmask = 1u32.wrapping_shl(db).wrapping_sub(1).wrapping_shl(ds);
        if let (Some(a), Some(b), Some(c)) = (
            info.srcshift.get_mut(i),
            info.destshift.get_mut(i),
            info.srcmask.get_mut(i),
        ) {
            *a = srcshift;
            *b = destshift;
            *c = srcmask;
        }
        if db != 0 {
            if sb != 0 {
                if let Some(p) = info.process.get_mut(i) {
                    *p = true;
                }
            } else {
                info.channelmask |= destmask;
            }
        }
    }
    info
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c get_relevant_argb_components.
fn relevant_components(info: &ArgbInfo, col: &[u8; 16]) -> [u32; 4] {
    let mut out = [0u32; 4];
    for (i, o) in out.iter_mut().enumerate() {
        if !at(&info.process, i) {
            continue;
        }
        let srcshift = at(&info.srcshift, i);
        let mut component = 0u32;
        let mut mask = at(&info.srcmask, i);
        let mut j = 0u32;
        while j < 4 && mask != 0 {
            let b = u32::from(at(col, j as usize)) & mask;
            let pos = j.wrapping_mul(8);
            component |= if srcshift < pos {
                b.wrapping_shl(pos.wrapping_sub(srcshift))
            } else {
                b.wrapping_shr(srcshift.wrapping_sub(pos))
            };
            mask >>= 8;
            j = j.wrapping_add(1);
        }
        *o = component;
    }
    out
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c make_argb_color (bits repeated down to the destination's width).
fn make_argb(info: &ArgbInfo, input: &[u32; 4]) -> u32 {
    let mut val = 0u32;
    for i in 0..4usize {
        if !at(&info.process, i) {
            continue;
        }
        let v = at(input, i);
        let dshift = i64::from(at(&info.dst.shift, i));
        let sbits = i64::from(at(&info.src.bits, i));
        let mut shift = i64::from(at(&info.destshift, i));
        while shift > dshift {
            val |= v.wrapping_shl(shift as u32);
            shift = shift.wrapping_sub(sbits);
        }
        val |= v
            .wrapping_shr(dshift.wrapping_sub(shift) as u32)
            .wrapping_shl(dshift as u32);
    }
    val | info.channelmask
}

/// Wine's struct d3dx_color_key: per channel (alpha, red, green, blue) the 8-bit range that
/// matches.
#[derive(Clone, Copy, Debug)]
struct ColorKey {
    min: [u8; 4],
    max: [u8; 4],
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_init_color_key: a channel narrower than 8 bits matches every 8-bit value that
/// rounds to the key's.
fn init_color_key(f: &Desc, key: u32) -> ColorKey {
    let mut ck = ColorKey {
        min: [0; 4],
        max: [0; 4],
    };
    for i in 0..4usize {
        let ctype = if i == 0 { f.a } else { f.rgb };
        let bits = u32::from(if ctype == Ct::Luma {
            at(&f.bits, 1)
        } else {
            at(&f.bits, i)
        });
        let k = ((key >> (24u32.wrapping_sub((i as u32).wrapping_mul(8)) & 31)) & 0xff) as u8;
        let (lo, hi) = if bits == 0 {
            (0x00, 0xff)
        } else if ctype == Ct::Float
            || (ctype == Ct::Snorm && bits > 8)
            || (ctype != Ct::Snorm && bits >= 8)
        {
            (k, k)
        } else {
            let mut conv = f32::from(k) / 255.0;
            let unique;
            if ctype == Ct::Snorm {
                let max_value = (1u32 << (bits.wrapping_sub(1) & 31)).wrapping_sub(1) as f32;
                unique = (1u32 << (bits & 31)).wrapping_sub(2) as f32;
                conv = (conv * 2.0) - 1.0;
                conv = (conv * max_value).round_ties_even() / max_value;
                conv = (conv + 1.0) / 2.0;
            } else {
                unique = (1u32 << (bits & 31)).wrapping_sub(1) as f32;
                conv = (conv * unique).round_ties_even() / unique;
            }
            conv *= 255.0;
            let slop = (255.0 - unique) / unique / 2.0;
            (
                clamp(conv - slop, 0.0, 255.0).round_ties_even() as u8,
                clamp(conv + slop, 0.0, 255.0).round_ties_even() as u8,
            )
        };
        if let (Some(a), Some(b)) = (ck.min.get_mut(i), ck.max.get_mut(i)) {
            *a = lo;
            *b = hi;
        }
    }
    ck
}

/// Whether an A8R8G8B8 pixel is inside the key's ranges.
fn keyed(ck: &ColorKey, pixel: u32) -> bool {
    (0..4usize).all(|i| {
        let c = ((pixel >> (24u32.wrapping_sub((i as u32).wrapping_mul(8)) & 31)) & 0xff) as u8;
        c >= at(&ck.min, i) && c <= at(&ck.max, i)
    })
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c linear_color_from_format (with check_color_key against A8R8G8B8).
fn linear_color(
    f: &Desc,
    src: &[u8; 16],
    palette: Option<&[[u8; 4]]>,
    ck: Option<&ColorKey>,
    flags: u32,
) -> Color {
    let mut c = to_color(f, src, palette);
    if flags & CONV_PM_ALPHA_IN != 0 {
        let w = c.v[3];
        for x in c.v.iter_mut().take(3) {
            *x = if w == 0.0 { 0.0 } else { *x / w };
        }
    }
    if flags & CONV_SRGB_IN != 0 {
        for x in c.v.iter_mut().take(3) {
            *x = libm::powf(*x, 2.2);
        }
    }
    if let Some(ck) = ck {
        let p = from_color(&desc(Id::B8G8R8A8), &c);
        let pixel = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        if keyed(ck, pixel) {
            c.v = [0.0; 4];
        }
    }
    c
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c format_from_linear_color.
fn from_linear(f: &Desc, c: &Color, flags: u32) -> [u8; 16] {
    let mut c = *c;
    if flags & CONV_SRGB_OUT != 0 {
        for x in c.v.iter_mut().take(3) {
            *x = libm::powf(*x, 1.0 / 2.2);
        }
    }
    if flags & CONV_PM_ALPHA_OUT != 0 {
        let w = c.v[3];
        for x in c.v.iter_mut().take(3) {
            *x *= w;
        }
    }
    from_color(f, &c)
}

/// What convert_argb_pixel needs beyond the pixel.
struct Conv<'a> {
    sd: Desc,
    dd: Desc,
    palette: Option<&'a [[u8; 4]]>,
    info: ArgbInfo,
    ck: Option<ColorKey>,
    ck_info: ArgbInfo,
    flags: u32,
}

impl<'a> Conv<'a> {
    fn new(
        sd: &Desc,
        dd: &Desc,
        palette: Option<&'a [[u8; 4]]>,
        ck: Option<ColorKey>,
        flags: u32,
    ) -> Self {
        Conv {
            sd: *sd,
            dd: *dd,
            palette,
            info: argb_info(sd, dd),
            ck,
            ck_info: argb_info(sd, &desc(Id::B8G8R8A8)),
            flags,
        }
    }

    /// Wine: dlls/d3dx9_36/d3dx_helpers.c convert_argb_pixel: bit shuffling between matching types of up to 4 bytes,
    /// else through a d3dx_color.
    fn pixel(&self, src: &[u8; 16]) -> [u8; 16] {
        if types_match(&self.sd, &self.dd)
            && self.sd.bpp <= 4
            && self.dd.bpp <= 4
            && self.flags == 0
        {
            let mut val = make_argb(&self.info, &relevant_components(&self.info, src));
            if let Some(ck) = &self.ck {
                let pixel = make_argb(&self.ck_info, &relevant_components(&self.ck_info, src));
                if keyed(ck, pixel) {
                    val = 0;
                }
            }
            let mut out = [0u8; 16];
            for (o, b) in out.iter_mut().zip(val.to_le_bytes()) {
                *o = b;
            }
            out
        } else {
            let c = linear_color(&self.sd, src, self.palette, self.ck.as_ref(), self.flags);
            from_linear(&self.dd, &c, self.flags)
        }
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c copy_pixels (block rows of the format, as they are).
fn copy_pixels(src: &Px, dst: &mut Px, size: [u32; 3], d: &Desc) {
    let row_bytes =
        div(size[0].wrapping_add(d.bw.wrapping_sub(1)), d.bw).wrapping_mul(d.block_bytes);
    let rows = div(size[1].wrapping_add(d.bh.wrapping_sub(1)), d.bh);
    for z in 0..size[2] {
        for y in 0..rows {
            let s = src.pos(0, y, z, 0);
            let row = src.read_row(s, row_bytes as usize);
            let p = dst.pos(0, y, z, 0);
            dst.write(p, &row);
        }
    }
}

impl Px {
    fn read_row(&self, pos: usize, n: usize) -> Vec<u8> {
        let mut v = vec![0u8; n];
        if let Some(src) = self.buf.get(pos..) {
            for (d, s) in v.iter_mut().zip(src) {
                *d = *s;
            }
        }
        v
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c convert_argb_pixels: min(src, dst) pixels converted, the rest of each destination
/// row and the rows below blacked out.
fn convert_pixels(src: &Px, ssize: [u32; 3], dst: &mut Px, dsize: [u32; 3], conv: &Conv) {
    let (sb, db) = (conv.sd.bpp, conv.dd.bpp);
    let [mw, mh, md] = [
        ssize[0].min(dsize[0]),
        ssize[1].min(dsize[1]),
        ssize[2].min(dsize[2]),
    ];
    for z in 0..md {
        for y in 0..mh {
            for x in 0..mw {
                let p = conv.pixel(&src.read(src.pos(x, y, z, sb), sb));
                let at = dst.pos(x, y, z, db);
                dst.write(at, p.get(..db as usize).unwrap_or(&[]));
            }
            if ssize[0] < dsize[0] {
                let at = dst.pos(mw, y, z, db);
                dst.fill(
                    at,
                    (db as usize).saturating_mul(dsize[0].wrapping_sub(ssize[0]) as usize),
                );
            }
        }
        if ssize[1] < dsize[1] {
            // Wine blacks out from dst + src height rows (not the slice's): slice 0's rows.
            let at = dst.pos(0, ssize[1], 0, 0);
            let n =
                (dst.row_pitch as usize).saturating_mul(dsize[1].wrapping_sub(ssize[1]) as usize);
            dst.fill(at, n);
        }
    }
    if ssize[2] < dsize[2] {
        let at = dst.pos(0, 0, ssize[2], 0);
        let n = (dst.slice_pitch as usize).saturating_mul(dsize[2].wrapping_sub(ssize[2]) as usize);
        dst.fill(at, n);
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c point_filter_argb_pixels: the source pixel at (x * sw / dw, ...).
fn point_filter(src: &Px, ssize: [u32; 3], dst: &mut Px, dsize: [u32; 3], conv: &Conv) {
    let (sb, db) = (conv.sd.bpp, conv.dd.bpp);
    let scale = |v: u32, s: u32, d: u32| div(v.wrapping_mul(s), d);
    for z in 0..dsize[2] {
        let sz = scale(z, ssize[2], dsize[2]);
        for y in 0..dsize[1] {
            let sy = scale(y, ssize[1], dsize[1]);
            for x in 0..dsize[0] {
                let sx = scale(x, ssize[0], dsize[0]);
                let p = conv.pixel(&src.read(src.pos(sx, sy, sz, sb), sb));
                let at = dst.pos(x, y, z, db);
                dst.write(at, p.get(..db as usize).unwrap_or(&[]));
            }
        }
    }
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c box_filter_argb_pixels: each destination pixel the mean of a 2x2 (x2) source box.
fn box_filter(src: &Px, ssize: [u32; 3], dst: &mut Px, conv: &Conv) {
    let (sb, db) = (conv.sd.bpp, conv.dd.bpp);
    let (rgb_unorm, rgb_snorm) = range(conv.sd.rgb);
    let (a_unorm, a_snorm) = range(conv.sd.a);
    let layers = if ssize[2] > 1 { 2 } else { 1 };
    let lin = |pos: usize| {
        linear_color(
            &conv.sd,
            &src.read(pos, sb),
            conv.palette,
            conv.ck.as_ref(),
            conv.flags,
        )
    };
    let mut z = 0;
    while z < ssize[2] {
        let mut y = 0;
        while y < ssize[1] {
            let mut x = 0;
            while x < ssize[0] {
                let mut c = Color {
                    v: [0.0; 4],
                    rgb_unorm,
                    rgb_snorm,
                    a_unorm,
                    a_snorm,
                };
                for i in 0..layers {
                    let base = src.pos(x, y, z.wrapping_add(i), sb);
                    let below = base.saturating_add(src.row_pitch as usize);
                    for p in [
                        base,
                        base.saturating_add(sb as usize),
                        below,
                        below.saturating_add(sb as usize),
                    ] {
                        let t = lin(p);
                        for (a, b) in c.v.iter_mut().zip(t.v) {
                            *a += b;
                        }
                    }
                }
                let scale = if ssize[2] > 1 { 0.125f32 } else { 0.25f32 };
                for a in c.v.iter_mut() {
                    *a *= scale;
                }
                let out = from_linear(&conv.dd, &c, conv.flags);
                let at = dst.pos(x >> 1, y >> 1, z >> 1, db);
                dst.write(at, out.get(..db as usize).unwrap_or(&[]));
                x = x.wrapping_add(2);
            }
            y = y.wrapping_add(2);
        }
        z = z.wrapping_add(2);
    }
}

fn intersect(a: [i32; 4], b: [i32; 4]) -> Option<[i32; 4]> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_pixels_decompress for DXT1-5: R8G8B8A8 pixels of the source's unaligned rect
/// (`is_dst`: of the destination's aligned blocks, decoding only the blocks the rect covers in
/// part, which the load overwrites in part; `unpremultiply`: DXT2/DXT4 colours divided by
/// alpha, dxt::decode_unpremultiplied).
fn decompress(px: &Px, d: &Desc, is_dst: bool, unpremultiply: bool) -> Result<(Px, Desc), u32> {
    let ud = desc(Id::R8G8B8A8);
    let [w, h, depth] = px.size;
    let row = w.wrapping_mul(ud.bpp);
    let slice = row.wrapping_mul(h);
    let mut out = Px {
        buf: zeroed(u64::from(slice).saturating_mul(u64::from(depth)))?,
        off: 0,
        row_pitch: row,
        slice_pitch: slice,
        palette: None,
        size: px.size,
        rect: [0, 0, w as i32, h as i32],
    };
    let aligned = if is_dst {
        let full = [0, 0, w as i32, h as i32];
        if full == px.rect {
            return Ok((out, ud));
        }
        full
    } else {
        let align = |v: i32, b: u32| {
            let m = (b as i32).wrapping_sub(1);
            v.wrapping_add(m) & !m
        };
        [0, 0, align(px.rect[2], d.bw), align(px.rect[3], d.bh)]
    };
    let (bw, bh) = (d.bw as i32, d.bh as i32);
    for z in 0..depth {
        let mut y = 0i32;
        while y < aligned[3] {
            let mut src_pos = px.pos(0, y.checked_div(bh).unwrap_or(0) as u32, z, 0);
            let mut x = 0i32;
            while x < aligned[2] {
                let block = px.read_row(src_pos, d.block_bytes as usize);
                let cell = [x, y, x.wrapping_add(bw), y.wrapping_add(bh)];
                if let Some(sr) = intersect(cell, px.rect) {
                    let (dl, dt) = (
                        sr[0].wrapping_sub(px.rect[0]),
                        sr[1].wrapping_sub(px.rect[1]),
                    );
                    let (bwid, bhgt) = (sr[2].wrapping_sub(sr[0]), sr[3].wrapping_sub(sr[1]));
                    let decoded = if unpremultiply {
                        dxt::decode_unpremultiplied(d.dxt(), &block)
                    } else {
                        dxt::decode(d.dxt(), &block)
                    };
                    if bwid != bw || bhgt != bh {
                        if !is_dst {
                            for yy in 0..bhgt {
                                for xx in 0..bwid {
                                    let i = sr[1]
                                        .wrapping_sub(y)
                                        .wrapping_add(yy)
                                        .wrapping_mul(4)
                                        .wrapping_add(sr[0].wrapping_sub(x).wrapping_add(xx));
                                    let p = decoded.get(i as usize).copied().unwrap_or_default();
                                    let at = out.pos(
                                        dl.wrapping_add(xx) as u32,
                                        dt.wrapping_add(yy) as u32,
                                        z,
                                        4,
                                    );
                                    out.write(at, &p);
                                }
                            }
                        } else {
                            // The whole block, partly overwritten by the load.
                            for (i, p) in decoded.iter().enumerate() {
                                let (xx, yy) = ((i & 3) as i32, (i >> 2) as i32);
                                if x.wrapping_add(xx) < w as i32 && y.wrapping_add(yy) < h as i32 {
                                    let at = out.pos(
                                        x.wrapping_add(xx) as u32,
                                        y.wrapping_add(yy) as u32,
                                        z,
                                        4,
                                    );
                                    out.write(at, p);
                                }
                            }
                        }
                    } else if !is_dst {
                        for (i, p) in decoded.iter().enumerate() {
                            let (xx, yy) = ((i & 3) as i32, (i >> 2) as i32);
                            let at = out.pos(
                                dl.wrapping_add(xx) as u32,
                                dt.wrapping_add(yy) as u32,
                                z,
                                4,
                            );
                            out.write(at, p);
                        }
                    }
                }
                src_pos = src_pos.saturating_add(d.block_bytes as usize);
                x = x.wrapping_add(bw);
            }
            y = y.wrapping_add(bh);
        }
    }
    Ok((out, ud))
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_pixels_unpack_index: P1/P2/P4 indices (most
/// significant bits first) as P8, one byte a pixel, with the source's palette.
fn unpack_index(px: &Px, d: &Desc) -> Result<(Px, Desc), u32> {
    let ud = desc(Id::P8);
    let [w, h, depth] = px.size;
    let row = w;
    let slice = row.wrapping_mul(h);
    let mut buf = zeroed(u64::from(slice).saturating_mul(u64::from(depth)))?;
    let shift = div(8, d.bw);
    let mask = ((1u32 << (shift & 31)).wrapping_sub(1)) as u8;
    for z in 0..depth {
        for y in 0..h {
            let mut src_at = px.pos(0, y, z, 0);
            let mut x = 0u32;
            while x < w {
                let packed = px.buf.get(src_at).copied().unwrap_or(0);
                for i in 0..d.bw {
                    if x.wrapping_add(i) >= w {
                        break;
                    }
                    let cur = d.bw.wrapping_sub(1).wrapping_sub(i).wrapping_mul(shift) & 7;
                    let at = (z as usize)
                        .wrapping_mul(slice as usize)
                        .wrapping_add((y as usize).wrapping_mul(row as usize))
                        .wrapping_add(x.wrapping_add(i) as usize);
                    if let Some(b) = buf.get_mut(at) {
                        *b = (packed >> cur) & mask;
                    }
                }
                x = x.wrapping_add(d.bw);
                src_at = src_at.wrapping_add(1);
            }
        }
    }
    let out = Px {
        buf,
        off: 0,
        row_pitch: row,
        slice_pitch: slice,
        palette: px.palette.clone(),
        size: px.size,
        rect: [0, 0, w as i32, h as i32],
    };
    Ok((out, ud))
}

/// The bytes of one pixel of `f` holding the colour `v` (r, g, b, a) in full range: Wine's
/// set_d3dx_color(.., RANGE_FULL, RANGE_FULL) and format_from_d3dx_color (D3DXFillTexture).
pub(super) fn encode_full(f: &Desc, v: [f32; 4]) -> [u8; 16] {
    from_color(
        f,
        &Color {
            v,
            ..Color::default()
        },
    )
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_pixels_compress: R8G8B8A8 pixels into DXT blocks (a partial block zero-filled).
fn compress(src: &Px, dst: &mut Px, d: &Desc) {
    let [w, h, depth] = src.size;
    for z in 0..depth {
        let mut y = 0;
        while y < h {
            let bh = d.bh.min(h.wrapping_sub(y));
            let mut x = 0;
            while x < w {
                let bw = d.bw.min(w.wrapping_sub(x));
                let mut block: dxt::Block = [[0; 4]; 16];
                for yy in 0..bh {
                    for xx in 0..bw {
                        let p = src.read(src.pos(x.wrapping_add(xx), y.wrapping_add(yy), z, 4), 4);
                        if let Some(b) = block.get_mut(yy.wrapping_mul(4).wrapping_add(xx) as usize)
                        {
                            *b = [p[0], p[1], p[2], p[3]];
                        }
                    }
                }
                let enc = dxt::encode(d.dxt(), &block);
                let at = dst.pos(div(x, d.bw), div(y, d.bh), z, d.block_bytes);
                dst.write(at, &enc);
                x = x.wrapping_add(d.bw);
            }
            y = y.wrapping_add(d.bh);
        }
    }
}

fn is_pow2(v: u32) -> bool {
    v & v.wrapping_sub(1) == 0
}

/// Whether `load` of `src` into `dst` is d3dx_load_pixels_from_pixels' "Everything matches,
/// simply copy the pixels": the same format and size, no colour key, no conversion flags
/// (`filter` as the caller passed it) and block-aligned rectangles. Such a copy reads no palette.
// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_load_pixels_from_pixels (lines 3207-3243)
pub(super) fn is_plain_copy(
    dst: &Px,
    dd: &Desc,
    src: &Px,
    sd: &Desc,
    mut filter: u32,
    color_key: u32,
) -> bool {
    if sd.flags & FMT_PM_ALPHA != 0 {
        filter |= D3DX_FILTER_PMA_IN;
    }
    if dd.flags & FMT_PM_ALPHA != 0 {
        filter |= D3DX_FILTER_PMA_OUT;
    }
    let flags = conv_flags(filter);
    let rect_size = |p: &Px| {
        [
            p.rect[2].wrapping_sub(p.rect[0]) as u32,
            p.rect[3].wrapping_sub(p.rect[1]) as u32,
            p.size[2],
        ]
    };
    let ssize = if sd.compressed() {
        rect_size(src)
    } else {
        src.size
    };
    let dsize = if dd.compressed() {
        rect_size(dst)
    } else {
        dst.size
    };
    sd.id == dd.id
        && dsize[0] == ssize[0]
        && dsize[0] & (dd.bw.wrapping_sub(1)) == 0
        && dsize[1] == ssize[1]
        && dsize[1] & (dd.bh.wrapping_sub(1)) == 0
        && dsize[2] == ssize[2]
        && color_key == 0
        && flags == 0
        && src.rect[0] & (sd.bw as i32).wrapping_sub(1) == 0
        && src.rect[1] & (sd.bh as i32).wrapping_sub(1) == 0
        && dst.rect[0] & (dd.bw as i32).wrapping_sub(1) == 0
        && dst.rect[1] & (dd.bh as i32).wrapping_sub(1) == 0
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_load_pixels_from_pixels: a plain copy when nothing changes, else
/// conversion (E_NOTIMPL from or to a packed format, or to an index or signed HILO format, as
/// Wine), decompressing and recompressing DXT around it; filters NONE (convert), BOX (when
/// exactly half size and a power of two, else as LINEAR or TRIANGLE) and POINT, which Wine also
/// uses for LINEAR and TRIANGLE.
pub(super) fn load(
    dst: &mut Px,
    dd: &Desc,
    src: &Px,
    sd: &Desc,
    filter: u32,
    color_key: u32,
) -> Result<(), u32> {
    let mut filter = filter;
    let mut color_key = color_key;
    if sd.flags & FMT_PM_ALPHA != 0 {
        filter |= D3DX_FILTER_PMA_IN;
    }
    if dd.flags & FMT_PM_ALPHA != 0 {
        filter |= D3DX_FILTER_PMA_OUT;
    }
    let flags = conv_flags(filter);
    let rect_size = |p: &Px| {
        [
            p.rect[2].wrapping_sub(p.rect[0]) as u32,
            p.rect[3].wrapping_sub(p.rect[1]) as u32,
            p.size[2],
        ]
    };
    let ssize = if sd.compressed() {
        rect_size(src)
    } else {
        src.size
    };
    let dsize_aligned = dst.size;
    let dsize = if dd.compressed() {
        rect_size(dst)
    } else {
        dsize_aligned
    };

    if is_plain_copy(dst, dd, src, sd, filter, color_key) {
        copy_pixels(src, dst, ssize, sd);
        return Ok(());
    }

    if !sd.conv_from() || !dd.conv_to() {
        crate::faked::faked!(
            "d3dx9",
            "D3DX pixel conversion from or to a packed, index or signed HILO format: E_NOTIMPL (as Wine)"
        );
        return Err(E_NOTIMPL);
    }

    if filter & 0xf == D3DX_FILTER_BOX {
        let half = (0..3).all(|i| (at(&ssize, i) >> 1).max(1) == at(&dsize, i));
        filter = if half {
            if !ssize.iter().all(|v| is_pow2(*v)) {
                (filter & !0xf) | D3DX_FILTER_LINEAR
            } else {
                filter
            }
        } else {
            (filter & !0xf) | D3DX_FILTER_TRIANGLE
        };
    }

    if sd.index() && sd.bw > 1 {
        let (unpacked, ud) = unpack_index(src, sd)?;
        return load(dst, dd, &unpacked, &ud, filter, color_key);
    }

    if sd.compressed() {
        // DXT2/DXT4 into a destination without premultiplied alpha (filter carries PMA_IN from
        // the source's format and PMA_OUT from the destination's, above): decoded with the colours
        // divided by alpha as Microsoft's d3dx9_27 does it (dxt::decode_unpremultiplied;
        // issue 980). Wine's D3DX_FILTER_PMA_IN conversion on the 8-bit pixels gives other
        // values (0xa3 for Microsoft's 0x79): Microsoft's wins, and the flag is spent here. A
        // premultiplied destination keeps the premultiplied colours: PMA_IN and PMA_OUT cancel
        // in conv_flags, as in Wine.
        // (As conv_flags decides it: PMA_IN without PMA_OUT, a caller's PMA_OUT included.)
        let unpremultiply = filter & D3DX_FILTER_PMA == D3DX_FILTER_PMA_IN;
        let (mut unc, ud) = decompress(src, sd, false, unpremultiply)?;
        unc.size = src.size;
        if unpremultiply {
            filter &= !D3DX_FILTER_PMA_IN;
        }
        // Wine's 32-bit d3dx9 drops the colour key for a compressed source (sizeof(void *) == 4).
        if !cfg!(feature = "x64") {
            color_key = 0;
        }
        return load(dst, dd, &unc, &ud, filter, color_key);
    }

    if dd.compressed() {
        let (unc, ud) = decompress(dst, dd, true, false)?;
        let [l, t, r, b] = dst.rect;
        let (off, mut sub) = pixels_init(
            &ud,
            unc.row_pitch,
            unc.slice_pitch,
            None,
            [l as u32, t as u32, r as u32, b as u32, 0, dst.size[2]],
        );
        sub.buf = unc.buf;
        sub.off = off as usize;
        load(&mut sub, &ud, src, sd, filter, color_key)?;
        let whole = Px {
            buf: sub.buf,
            off: 0,
            row_pitch: unc.row_pitch,
            slice_pitch: unc.slice_pitch,
            palette: None,
            size: dsize_aligned,
            rect: [0, 0, dsize_aligned[0] as i32, dsize_aligned[1] as i32],
        };
        compress(&whole, dst, dd);
        return Ok(());
    }

    let ck = (color_key != 0).then(|| init_color_key(sd, color_key));
    let conv = Conv::new(sd, dd, src.palette.as_deref(), ck, flags);
    match filter & 0xf {
        D3DX_FILTER_NONE => convert_pixels(src, ssize, dst, dsize, &conv),
        D3DX_FILTER_BOX => box_filter(src, ssize, dst, &conv),
        // LINEAR and TRIANGLE (D3DX_DEFAULT's) are a point filter, as in Wine (Wine:
        // dlls/d3dx9_36/d3dx_helpers.c d3dx_load_pixels_from_pixels, "Unhandled filter" FIXME);
        // not a faked! site: it does what Wine does, and D3DX_DEFAULT would make every
        // converting load fatal under THESEUS_STRICT.
        _ => point_filter(src, ssize, dst, dsize, &conv),
    }
    Ok(())
}
