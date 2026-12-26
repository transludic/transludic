// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// Surface loading and saving after Wine's (format matching, the DDS and TGA writers).
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/surface.c:
//   Copyright (C) 2009-2010 Tony Wasserka
//   Copyright (C) 2012 Józef Kucia
// Wine 12.0-rc1 dlls/d3dx9_36/d3dx_helpers.c:
//   Copyright 2025 Connor McAdams for CodeWeavers
// Wine 12.0-rc1 dlls/d3dx9_36/util.c:
//   Copyright (C) 2009 Tony Wasserka
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! D3DXLoadSurfaceFromMemory and D3DXSaveSurfaceToFileA, Wine's (dlls/d3dx9_36/surface.c,
//! d3dx_helpers.c d3dx_save_pixels_to_memory, util.c) over pixel.rs.
//!
//! Saving: DDS and TGA are Wine's own writers; BMP/DIB and PNG go through WIC in Wine and are
//! written here (BMP as windowscodecs/bmpencode.c lays it out; PNG with its zlib stream in
//! stored blocks: a valid PNG of the same pixels, bigger than libpng's, with no crate added).
//! JPG needs a DCT encoder: refused with D3DERR_INVALIDCALL, Wine's answer when WIC has no
//! encoder, through faked!.

use runtime::Context;

use super::pixel::{self, Desc, Id, Px};
use super::{D3DERR_INVALIDCALL, D3DX_DEFAULT, E_FAIL, S_OK};
use crate::{com::note, faked::faked, guest, kernel32};

const E_NOTIMPL: u32 = 0x8000_4001;
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DUSAGE_DEPTHSTENCIL: u32 = 2;
const D3DLOCK_READONLY: u32 = 0x10;

/// D3DSURFACE_DESC { Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality, Width,
/// Height }.
pub(super) struct SurfDesc {
    pub format: u32,
    pub usage: u32,
    pub multisample: u32,
    pub width: u32,
    pub height: u32,
}

/// Guest scratch memory for the d3d9 calls' out structures, freed on drop... by `done`.
pub(super) struct Scratch(u32);

impl Scratch {
    pub(super) fn new(ctx: &mut Context) -> Scratch {
        Scratch::sized(ctx, 64)
    }
    /// `size` bytes (D3DCAPS9 needs 304).
    pub(super) fn sized(ctx: &mut Context, size: u32) -> Scratch {
        Scratch(kernel32::lock().process_heap.alloc(&mut ctx.memory, size))
    }
    pub(super) fn addr(&self) -> u32 {
        self.0
    }
    pub(super) fn done(self, ctx: &mut Context) {
        kernel32::lock().process_heap.free(&mut ctx.memory, self.0);
    }
}

pub(super) fn get_desc(ctx: &mut Context, scratch: &Scratch, surface: u32) -> Option<SurfDesc> {
    if crate::d3d9::IDirect3DSurface9::GetDesc(ctx, surface, scratch.0) != S_OK {
        return None;
    }
    let d: [u32; 8] = ctx.memory.read(scratch.0);
    Some(SurfDesc {
        format: d[0],
        usage: d[2],
        multisample: d[4],
        width: d[6],
        height: d[7],
    })
}

/// LockRect of `rect` (None: the whole surface): (pBits, Pitch).
// Wine: dlls/d3dx9_36/surface.c lock_surface: when LockRect fails on a non-lockable
// D3DPOOL_DEFAULT surface (render target or static default texture), d3dx9 accesses its pixels
// via a staging surface (here d3d9::lock_bits_raw reads back GL targets and marks writes dirty).
pub(super) fn lock_rect(
    ctx: &mut Context,
    scratch: &Scratch,
    surface: u32,
    rect: Option<[i32; 4]>,
    flags: u32,
) -> Result<(u32, u32), u32> {
    let locked = scratch.0;
    let r = scratch.0.wrapping_add(16);
    let rect_ptr = match rect {
        Some(rc) => {
            ctx.memory.write(r, rc);
            r
        }
        None => 0,
    };
    let hr = crate::d3d9::IDirect3DSurface9::LockRect(ctx, surface, locked, rect_ptr, flags);
    if hr == S_OK {
        let [pitch, bits]: [u32; 2] = ctx.memory.read(locked);
        return Ok((bits, pitch));
    }
    let can_raw = crate::d3d9::lock()
        .objects
        .get(&surface)
        .is_some_and(|o| o.pool == 0 && o.unlockable && o.locks == 0);
    if can_raw {
        let (pitch, bits) = crate::d3d9::lock_bits_raw(ctx, surface, rect_ptr, flags)?;
        return Ok((bits, pitch));
    }
    Err(hr)
}

pub(super) fn unlock(ctx: &mut Context, surface: u32) -> u32 {
    crate::d3d9::IDirect3DSurface9::UnlockRect(ctx, surface)
}

/// A RECT from the guest.
pub(super) fn read_rect(ctx: &Context, p: u32) -> [i32; 4] {
    ctx.memory.read(p)
}

/// PALETTEENTRY[256] from the guest, or None for NULL.
pub(super) fn read_palette(ctx: &Context, p: u32) -> Option<Vec<[u8; 4]>> {
    if p == 0 {
        return None;
    }
    let bytes = guest::bytes(&ctx.memory, p, 1024)?;
    Some(
        bytes
            .chunks_exact(4)
            .map(|c| {
                let mut e = [0u8; 4];
                for (d, s) in e.iter_mut().zip(c) {
                    *d = *s;
                }
                e
            })
            .collect(),
    )
}

/// Wine: dlls/d3dx9_36/d3dx9_private.h d3dx9_handle_load_filter: D3DX_DEFAULT is TRIANGLE | DITHER; an
/// invalid filter is D3DERR_INVALIDCALL.
pub(super) fn handle_load_filter(filter: u32) -> Result<u32, u32> {
    let filter = if filter == D3DX_DEFAULT {
        pixel::D3DX_FILTER_TRIANGLE | pixel::D3DX_FILTER_DITHER
    } else {
        filter
    };
    if pixel::validate_filter(filter) {
        Ok(filter)
    } else {
        Err(D3DERR_INVALIDCALL)
    }
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c get_aligned_rect (lines 3390-3403) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c get_aligned_rect: out to whole blocks, not past the surface.
pub(super) fn aligned_rect(r: [i32; 4], w: u32, h: u32, d: &Desc) -> [i32; 4] {
    let (bw, bh) = (d.bw as i32, d.bh as i32);
    let mut a = r;
    if a[0] & bw.wrapping_sub(1) != 0 {
        a[0] &= !bw.wrapping_sub(1);
    }
    if a[1] & bh.wrapping_sub(1) != 0 {
        a[1] &= !bh.wrapping_sub(1);
    }
    if a[2] & bw.wrapping_sub(1) != 0 && a[2] as u32 != w {
        a[2] = ((a[2].wrapping_add(bw.wrapping_sub(1)) & !bw.wrapping_sub(1)) as u32).min(w) as i32;
    }
    if a[3] & bh.wrapping_sub(1) != 0 && a[3] as u32 != h {
        a[3] = ((a[3].wrapping_add(bh.wrapping_sub(1)) & !bh.wrapping_sub(1)) as u32).min(h) as i32;
    }
    a
}

// provenance: wine-port dlls/d3dx9_36/surface.c d3dx_load_surface_from_memory dst_rect check (lines 293-295) and D3DXSaveSurfaceToFileInMemory (same expression) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's rect check for a surface (LONG against UINT compares unsigned, as in C).
pub(super) fn rect_invalid(r: [i32; 4], w: u32, h: u32) -> bool {
    r[0] > r[2] || r[2] as u32 > w || r[1] > r[3] || r[3] as u32 > h || r[0] < 0 || r[1] < 0
}

/// Copy `px.span()` bytes from guest `addr` into `px` (None when they aren't guest memory:
/// Wine would fault reading them).
pub(super) fn fill_from_guest(ctx: &Context, px: &mut Px, d: &Desc, addr: u32) -> Option<()> {
    let span = px.span(d);
    px.buf = guest::bytes(&ctx.memory, addr, span)?.to_vec();
    px.off = 0;
    Some(())
}

/// Where d3dx_load_surface_from_memory's source pixels are: guest memory (with a guest
/// palette pointer), or a decoded image level in a host buffer (d3dx_image_get_pixels).
pub(super) enum Source<'a> {
    Guest {
        memory: u32,
        pitch: u32,
        palette: u32,
    },
    Host(&'a Px),
}

// provenance: wine-port dlls/d3dx9_36/surface.c d3dx_load_surface_from_memory (lines 266-326) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/surface.c d3dx_load_surface_from_memory (after the export's checks).
#[allow(clippy::too_many_arguments)]
pub(super) fn load_surface_from_memory(
    ctx: &mut Context,
    scratch: &Scratch,
    dst_surface: u32,
    dst_palette: u32,
    dst_rect: u32,
    source: Source,
    sd: &Desc,
    src_rect: [i32; 4],
    filter: u32,
    color_key: u32,
) -> u32 {
    let Some(desc) = get_desc(ctx, scratch, dst_surface) else {
        return D3DERR_INVALIDCALL;
    };
    if desc.multisample != 0 {
        // Wine: "Multisampled destination surface, doing nothing."
        return S_OK;
    }
    let rect = if dst_rect == 0 {
        [0, 0, desc.width as i32, desc.height as i32]
    } else {
        let r = read_rect(ctx, dst_rect);
        if rect_invalid(r, desc.width, desc.height) {
            return D3DERR_INVALIDCALL;
        }
        if r[0] == r[2] || r[1] == r[3] {
            return S_OK;
        }
        r
    };
    let Some(dd) = pixel::from_d3dformat(desc.format).map(pixel::desc) else {
        // Wine: an unknown destination format fails the conversion (E_NOTIMPL) after locking.
        faked!(
            "d3dx9",
            "D3DXLoadSurfaceFromMemory: a destination format D3DX doesn't know: E_NOTIMPL (as Wine)"
        );
        return E_NOTIMPL;
    };
    let [l, t, r, b] = src_rect;
    let src = match source {
        Source::Guest {
            memory,
            pitch,
            palette,
        } => {
            let src_pal = read_palette(ctx, palette);
            let (off, mut src) = pixel::pixels_init(
                sd,
                pitch,
                0,
                src_pal,
                [l as u32, t as u32, r as u32, b as u32, 0, 1],
            );
            if fill_from_guest(ctx, &mut src, sd, memory.wrapping_add(off)).is_none() {
                return D3DERR_INVALIDCALL;
            }
            src
        }
        Source::Host(px) => {
            let (off, mut src) = pixel::pixels_init(
                sd,
                px.row_pitch,
                0,
                px.palette.clone(),
                [l as u32, t as u32, r as u32, b as u32, 0, 1],
            );
            // A copy the host may not have room for (a 32-bit process's image): refused as
            // Microsoft's d3dx9_27 refuses an image too large to load, not an abort.
            let mut buf = Vec::new();
            if buf.try_reserve_exact(px.buf.len()).is_err() {
                return super::image::D3DXERR_INVALIDDATA;
            }
            buf.extend_from_slice(&px.buf);
            src.buf = buf;
            src.off = off as usize;
            src
        }
    };

    let aligned = aligned_rect(rect, desc.width, desc.height, &dd);
    if desc.usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0 {
        // Wine locks a copy (lock_surface's temporary surface) and UpdateSurface()s it in; here
        // the render target's guest copy is written, which GL may not take up (issue 330).
        faked!(
            "d3dx9",
            "D3DXLoadSurfaceFromMemory into a render target or depth surface: only its guest copy is written"
        );
    }
    let (bits, pitch) = match lock_rect(ctx, scratch, dst_surface, Some(aligned), 0) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let dst_pal = read_palette(ctx, dst_palette);
    let mut dst = Px {
        buf: Vec::new(),
        off: 0,
        row_pitch: pitch,
        slice_pitch: 0,
        palette: dst_pal,
        size: [
            aligned[2].wrapping_sub(aligned[0]) as u32,
            aligned[3].wrapping_sub(aligned[1]) as u32,
            1,
        ],
        rect: [
            rect[0].wrapping_sub(aligned[0]),
            rect[1].wrapping_sub(aligned[1]),
            rect[2].wrapping_sub(aligned[0]),
            rect[3].wrapping_sub(aligned[1]),
        ],
    };
    if fill_from_guest(ctx, &mut dst, &dd, bits).is_none() {
        unlock(ctx, dst_surface);
        return D3DERR_INVALIDCALL;
    }
    if sd.index()
        && !dd.index()
        && src.palette.is_none()
        && !pixel::is_plain_copy(&dst, &dd, &src, sd, filter, color_key)
    {
        // A converted index source needs its palette (Wine reads the NULL one and faults); a
        // plain copy never looks at it, and an index destination is refused by the conversion
        // itself (E_NOTIMPL) before the palette matters.
        unlock(ctx, dst_surface);
        return D3DERR_INVALIDCALL;
    }
    if let Err(hr) = pixel::load(&mut dst, &dd, &src, sd, filter, color_key) {
        unlock(ctx, dst_surface);
        return hr;
    }
    guest::write_bytes(&mut ctx.memory, bits, &dst.buf);
    unlock(ctx, dst_surface)
}

/// Wine: dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromMemory: D3DERR_INVALIDCALL for a NULL surface, source or
/// source rect or an invalid filter; E_FAIL for D3DFMT_UNKNOWN or an empty or inverted source
/// rect; E_NOTIMPL for a source format D3DX doesn't know (and, as Wine, for conversions it
/// can't do); else the pixels converted and filtered into the destination rect (D3D_OK, or
/// UnlockRect's answer).
#[win32_derive::dllexport]
pub fn D3DXLoadSurfaceFromMemory(
    ctx: &mut Context,
    pDestSurface: u32,
    pDestPalette: u32,
    pDestRect: u32,
    pSrcMemory: u32,
    SrcFormat: u32,
    SrcPitch: u32,
    pSrcPalette: u32,
    pSrcRect: u32,
    Filter: u32,
    ColorKey: u32,
) -> u32 {
    note("D3DXLoadSurfaceFromMemory");
    if pDestSurface == 0 || pSrcMemory == 0 || pSrcRect == 0 {
        return D3DERR_INVALIDCALL;
    }
    let filter = match handle_load_filter(Filter) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let src_rect = read_rect(ctx, pSrcRect);
    if SrcFormat == 0 || src_rect[0] >= src_rect[2] || src_rect[1] >= src_rect[3] {
        return E_FAIL;
    }
    let Some(sd) = pixel::from_d3dformat(SrcFormat).map(pixel::desc) else {
        faked!(
            "d3dx9",
            "D3DXLoadSurfaceFromMemory: a source format D3DX doesn't know: E_NOTIMPL (as Wine)"
        );
        return E_NOTIMPL;
    };
    let scratch = Scratch::new(ctx);
    let hr = load_surface_from_memory(
        ctx,
        &scratch,
        pDestSurface,
        pDestPalette,
        pDestRect,
        Source::Guest {
            memory: pSrcMemory,
            pitch: SrcPitch,
            palette: pSrcPalette,
        },
        &sd,
        src_rect,
        filter,
        ColorKey,
    );
    scratch.done(ctx);
    hr
}

// provenance-begin: wine-data/fact include/d3dx9tex.h; dlls/d3dx9_36/d3dx_helpers.c DDS defines
// ---- saving ----

const D3DXIFF_BMP: u32 = 0;
const D3DXIFF_JPG: u32 = 1;
const D3DXIFF_TGA: u32 = 2;
const D3DXIFF_PNG: u32 = 3;
const D3DXIFF_DDS: u32 = 4;
const D3DXIFF_PPM: u32 = 5;
const D3DXIFF_DIB: u32 = 6;
const D3DXIFF_HDR: u32 = 7;
const D3DXIFF_PFM: u32 = 8;

const DDS_PF_ALPHA: u32 = 0x1;
const DDS_PF_ALPHA_ONLY: u32 = 0x2;
const DDS_PF_FOURCC: u32 = 0x4;
const DDS_PF_INDEXED: u32 = 0x20;
const DDS_PF_RGB: u32 = 0x40;
const DDS_PF_LUMINANCE: u32 = 0x20000;
const DDS_PF_BUMPLUMINANCE: u32 = 0x40000;
// provenance-end
const DDS_PF_BUMPDUDV: u32 = 0x80000;

const fn cc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

// provenance: wine-data dlls/d3dx9_36/d3dx_helpers.c [dds_pixel_formats] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c dds_pixel_formats (the first entry for a format), as
/// (flags, fourcc, bpp, rmask, gmask, bmask, amask).
pub(super) fn dds_pixel_format(id: Id) -> Option<[u32; 7]> {
    use Id::*;
    let f = DDS_PF_FOURCC;
    let rgb = DDS_PF_RGB;
    let rgba = DDS_PF_RGB | DDS_PF_ALPHA;
    #[rustfmt::skip]
    let pf = match id {
        Uyvy => [f, cc(b"UYVY"), 0, 0, 0, 0, 0],
        Yuy2 => [f, cc(b"YUY2"), 0, 0, 0, 0, 0],
        R8G8B8G8 => [f, cc(b"RGBG"), 0, 0, 0, 0, 0],
        G8R8G8B8 => [f, cc(b"GRGB"), 0, 0, 0, 0, 0],
        Dxt1 => [f, cc(b"DXT1"), 0, 0, 0, 0, 0],
        Dxt2 => [f, cc(b"DXT2"), 0, 0, 0, 0, 0],
        Dxt3 => [f, cc(b"DXT3"), 0, 0, 0, 0, 0],
        Dxt4 => [f, cc(b"DXT4"), 0, 0, 0, 0, 0],
        Dxt5 => [f, cc(b"DXT5"), 0, 0, 0, 0, 0],
        R16G16B16A16 => [f, 0x24, 0, 0, 0, 0, 0],
        U16V16W16Q16 => [f, 0x6e, 0, 0, 0, 0, 0],
        R16F => [f, 0x6f, 0, 0, 0, 0, 0],
        R16G16F => [f, 0x70, 0, 0, 0, 0, 0],
        R16G16B16A16F => [f, 0x71, 0, 0, 0, 0, 0],
        R32F => [f, 0x72, 0, 0, 0, 0, 0],
        R32G32F => [f, 0x73, 0, 0, 0, 0, 0],
        R32G32B32A32F => [f, 0x74, 0, 0, 0, 0, 0],
        U8V8Cx => [f, 0x75, 0, 0, 0, 0, 0],
        B2G3R3 => [rgb, 0, 8, 0xe0, 0x1c, 0x03, 0],
        B5G6R5 => [rgb, 0, 16, 0xf800, 0x07e0, 0x001f, 0],
        B5G5R5X1 => [rgb, 0, 16, 0x7c00, 0x03e0, 0x001f, 0],
        B4G4R4X4 => [rgb, 0, 16, 0x0f00, 0x00f0, 0x000f, 0],
        B8G8R8 => [rgb, 0, 24, 0xff0000, 0x00ff00, 0x0000ff, 0],
        B8G8R8X8 => [rgb, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0],
        R16G16 => [rgb, 0, 32, 0x0000ffff, 0xffff0000, 0, 0],
        R8G8B8X8 => [rgb, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0],
        B2G3R3A8 => [rgba, 0, 16, 0x00e0, 0x001c, 0x0003, 0xff00],
        B5G5R5A1 => [rgba, 0, 16, 0x7c00, 0x03e0, 0x001f, 0x8000],
        B4G4R4A4 => [rgba, 0, 16, 0x0f00, 0x00f0, 0x000f, 0xf000],
        B8G8R8A8 => [rgba, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0xff000000],
        R8G8B8A8 => [rgba, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0xff000000],
        R10G10B10A2 => [rgba, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000],
        B10G10R10A2 => [rgba, 0, 32, 0x000003ff, 0x000ffc00, 0x3ff00000, 0xc0000000],
        P8 => [DDS_PF_INDEXED, 0, 8, 0, 0, 0, 0],
        P8A8 => [DDS_PF_INDEXED | DDS_PF_ALPHA, 0, 16, 0, 0, 0, 0xff00],
        L8 => [DDS_PF_LUMINANCE, 0, 8, 0x00ff, 0, 0, 0],
        L16 => [DDS_PF_LUMINANCE, 0, 16, 0xffff, 0, 0, 0],
        L4A4 => [DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 8, 0x000f, 0, 0, 0x00f0],
        L8A8 => [DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 16, 0x00ff, 0, 0, 0xff00],
        A8 => [DDS_PF_ALPHA_ONLY, 0, 8, 0, 0, 0, 0xff],
        U8V8 => [DDS_PF_BUMPDUDV, 0, 16, 0x000000ff, 0x0000ff00, 0, 0],
        U16V16 => [DDS_PF_BUMPDUDV, 0, 32, 0x0000ffff, 0xffff0000, 0, 0],
        U8V8W8Q8 => [DDS_PF_BUMPDUDV, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0xff000000],
        U10V10W10A2 => [DDS_PF_BUMPDUDV | DDS_PF_ALPHA, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000],
        U8V8L8X8 => [DDS_PF_BUMPLUMINANCE, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0],
        // Internal formats: no DDS pixel format.
        R16G16B16 | P1 | P2 | P4 => return None,
    };
    Some(pf)
}

// provenance-begin: wine-port dlls/d3dx9_36/d3dx_helpers.c d3dx_init_dds_header (lines 547-590) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_init_dds_header for a 2D texture of one level, with its 'DDS ' signature: 128
/// bytes.
pub(super) fn dds_header(id: Id, size: [u32; 3]) -> Vec<u8> {
    dds_header_ex(id, size, 1, false)
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [dds header writer] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_init_dds_header: `mips` levels, a cube map when
/// `cube`.
pub(super) fn dds_header_ex(id: Id, size: [u32; 3], mips: u32, cube: bool) -> Vec<u8> {
    let pf = dds_pixel_format(id).unwrap_or_default();
    let mut flags: u32 = 0x1 | 0x2 | 0x4 | 0x1000; // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    let mut caps: u32 = 0x1000; // DDS_CAPS_TEXTURE
    let (mut depth, mut caps2) = (0u32, 0u32);
    if size[2] > 1 {
        flags |= 0x80_0000; // DDS_DEPTH
        depth = size[2];
        caps2 |= 0x20_0000; // DDS_CAPS2_VOLUME
    }
    let mut miplevels = 0u32;
    if mips > 1 {
        flags |= 0x2_0000; // DDS_MIPMAPCOUNT
        caps |= 0x40_0000 | 0x8; // DDS_CAPS_MIPMAP | DDS_CAPS_COMPLEX
        miplevels = mips;
    }
    if cube {
        caps |= 0x8; // DDS_CAPS_COMPLEX
        caps2 |= 0x200 | 0xfc00; // DDS_CAPS2_CUBEMAP | DDS_CAPS2_CUBEMAP_ALL_FACES
    }
    if pf[0] & (DDS_PF_ALPHA | DDS_PF_ALPHA_ONLY) != 0 {
        caps |= 0x2; // DDSCAPS_ALPHA
    }
    if pf[0] & DDS_PF_INDEXED != 0 {
        caps |= 0x100; // DDSCAPS_PALETTE
    }
    let mut words: Vec<u32> = vec![
        cc(b"DDS "),
        124,
        flags,
        size[1],
        size[0],
        0,
        depth,
        miplevels,
    ];
    words.extend([0u32; 11]);
    words.push(32);
    words.extend(pf);
    words.extend([caps, caps2, 0, 0, 0]);
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}
// provenance-end

// provenance-begin: wine-data dlls/d3dx9_36/d3dx_helpers.c tga/png/jpg/bmp_save_pixel_formats and unimplemented_bmp_save_pixel_formats (lines 752-800) (LGPL-2.1-or-later)
const TGA_FORMATS: &[Id] = &[Id::B8G8R8, Id::B8G8R8A8];
const PNG_FORMATS: &[Id] = &[Id::B8G8R8, Id::B8G8R8A8, Id::R16G16B16A16];
const JPG_FORMATS: &[Id] = &[Id::B8G8R8];
const BMP_FORMATS: &[Id] = &[
    Id::B5G5R5X1,
    Id::B5G6R5,
    Id::B8G8R8,
    Id::B8G8R8X8,
    Id::B8G8R8A8,
    Id::P8,
];
/// Wine: dlls/d3dx9_36/d3dx_helpers.c unimplemented_bmp_save_pixel_formats (E_NOTIMPL, a FIXME in Wine).
const BMP_UNIMPLEMENTED: &[Id] = &[
    Id::A8,
    Id::P8A8,
    Id::L8A8,
    Id::L16,
    Id::B2G3R3,
    Id::R16F,
    Id::R16G16F,
    Id::R16G16,
    Id::R32F,
    Id::R32G32F,
    Id::B4G4R4X4,
    Id::B4G4R4A4,
    Id::B2G3R3A8,
    Id::B5G5R5A1,
    Id::R8G8B8X8,
    Id::R8G8B8A8,
    Id::B10G10R10A2,
    Id::R10G10B10A2,
];
// provenance-end

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [d3dx_get_closest_d3dx_pixel_format_id] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_get_closest_d3dx_pixel_format_id: the format itself if listed, else the best
/// scored (channel types, channel counts, bit differences), None if none can be converted to.
fn closest(list: &[Id], id: Id) -> Option<Id> {
    if list.contains(&id) {
        return Some(id);
    }
    let f = match id {
        Id::P8 | Id::P8A8 | Id::Dxt1 | Id::Dxt2 | Id::Dxt3 | Id::Dxt4 | Id::Dxt5 => {
            pixel::desc(Id::B8G8R8A8)
        }
        _ => pixel::desc(id),
    };
    use pixel::Ct;
    let alpha_only = f.a != Ct::Empty && f.rgb == Ct::Empty;
    let rgb_only = f.a == Ct::Empty && f.rgb != Ct::Empty;
    let nz = |b: u8| i32::from(b != 0);
    let rgb_channels = if f.rgb == Ct::Luma {
        3
    } else {
        nz(f.bits[1])
            .wrapping_add(nz(f.bits[2]))
            .wrapping_add(nz(f.bits[3]))
    };
    let a_channel = nz(f.bits[0]);
    let mut best: Option<(i32, Id)> = None;
    for &cand in list {
        let c = pixel::desc(cand);
        if !c.conv_to()
            || (alpha_only && c.a == Ct::Empty)
            || (rgb_only && c.rgb == Ct::Empty)
            || (f.rgb == Ct::Snorm && c.rgb != Ct::Snorm)
            || (f.rgb == Ct::Shilo && c.rgb != Ct::Shilo)
        {
            continue;
        }
        let c_rgb = nz(c.bits[1])
            .wrapping_add(nz(c.bits[2]))
            .wrapping_add(nz(c.bits[3]));
        let c_a = nz(c.bits[0]);
        let mut score: i32 = if types_match_pub(&c, &f) { 512 } else { 0 };
        score = score.wrapping_sub(c_a.wrapping_sub(a_channel).wrapping_abs().wrapping_mul(32));
        score = score.wrapping_sub(
            c_rgb
                .wrapping_sub(rgb_channels)
                .wrapping_abs()
                .wrapping_mul(32),
        );
        for (j, (cb, fb)) in c.bits.iter().zip(f.bits.iter()).enumerate() {
            let diff = i32::from(*cb).wrapping_sub(i32::from(*fb));
            let weight = if diff < 0 {
                diff.wrapping_neg().wrapping_mul(8)
            } else {
                diff
            };
            score = score.wrapping_sub(weight.wrapping_mul(if j == 0 { 1 } else { 2 }));
        }
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, cand));
        }
    }
    best.map(|(_, id)| id)
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.h format_types_match (lines 372-384) (LGPL-2.1-or-later)
/// format_types_match (pixel.rs keeps its own private).
fn types_match_pub(src: &Desc, dst: &Desc) -> bool {
    use pixel::Ct;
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

/// The WIC encoders' input: `px`'s rows, `row_bytes` each.
fn rows(px: &Px, row_bytes: usize) -> Vec<Vec<u8>> {
    (0..px.size[1])
        .map(|y| {
            let start = px
                .off
                .saturating_add((y as usize).saturating_mul(px.row_pitch as usize));
            let mut row = vec![0u8; row_bytes];
            if let Some(src) = px.buf.get(start..) {
                for (d, s) in row.iter_mut().zip(src) {
                    *d = *s;
                }
            }
            row
        })
        .collect()
}

// provenance: wine-informed dlls/windowscodecs/bmpencode.c BmpFrameEncode_Commit (borderline: see plans/PROVENANCE_INVENTORY.md)
/// windowscodecs/bmpencode.c BmpFrameEncode_Commit: BITMAPFILEHEADER, a BITMAPINFOHEADER (with
/// the 3 masks for 565's BI_BITFIELDS), the palette (P8: 256 entries, alpha 0xff), bottom-up
/// rows padded to 4 bytes. A8R8G8B8 is written as X8R8G8B8 (d3dx_pixels_save_wic, as native).
fn encode_bmp(px: &Px, id: Id) -> Vec<u8> {
    let (bpp, bitfields): (u32, bool) = match id {
        Id::B5G5R5X1 => (16, false),
        Id::B5G6R5 => (16, true),
        Id::B8G8R8 => (24, false),
        Id::P8 => (8, false),
        _ => (32, false),
    };
    let [w, h, _] = px.size;
    let stride = (w.wrapping_mul(bpp).wrapping_add(31) >> 5).wrapping_mul(4);
    let row_bytes = (bpp.wrapping_mul(w).wrapping_add(7) >> 3) as usize;
    let colors: u32 = if bpp <= 8 { 256 } else { 0 };
    let info_size: u32 = if bitfields { 40 + 12 } else { 40 };
    let image = stride.wrapping_mul(h);
    let off_bits = 14u32
        .wrapping_add(info_size)
        .wrapping_add(colors.wrapping_mul(4));
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend(off_bits.wrapping_add(image).to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(off_bits.to_le_bytes());
    for v in [40, w, h] {
        out.extend(v.to_le_bytes());
    }
    out.extend(1u16.to_le_bytes());
    out.extend((bpp as u16).to_le_bytes());
    for v in [if bitfields { 3 } else { 0 }, image, 0, 0, colors, colors] {
        out.extend(v.to_le_bytes());
    }
    if bitfields {
        for v in [0xf800u32, 0x07e0, 0x001f] {
            out.extend(v.to_le_bytes());
        }
    }
    if colors != 0 {
        let pal = px.palette.clone().unwrap_or_default();
        for i in 0..256usize {
            let [r, g, b, _] = pal.get(i).copied().unwrap_or_default();
            out.extend([b, g, r, 0xff]);
        }
    }
    let rows = rows(px, row_bytes);
    for row in rows.iter().rev() {
        let mut padded = row.clone();
        padded.resize(stride as usize, 0);
        out.extend(padded);
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = a.wrapping_add(u32::from(x)).checked_rem(65521).unwrap_or(0);
        b = b.wrapping_add(a).checked_rem(65521).unwrap_or(0);
    }
    (b << 16) | a
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend(crc32(&body).to_be_bytes());
}

/// A PNG of `px` (B8G8R8: RGB 8; B8G8R8A8: RGBA 8; R16G16B16A16: RGBA 16, big-endian samples),
/// each row filter 0, its zlib stream in stored deflate blocks. WIC's PNG (libpng) compresses;
/// the pixels are the same. Differs from Wine (bigger file), not less.
fn encode_png(px: &Px, id: Id) -> Vec<u8> {
    let [w, h, _] = px.size;
    let (bytes, color_type, depth) = match id {
        Id::B8G8R8 => (3usize, 2u8, 8u8),
        Id::R16G16B16A16 => (8, 6, 16),
        _ => (4, 6, 8),
    };
    let mut raw = Vec::new();
    for row in rows(px, (w as usize).saturating_mul(bytes)) {
        raw.push(0u8);
        // PNG's channel order (RGB, RGBA; 16-bit samples big-endian) from D3DX's bytes.
        let order: &[usize] = match id {
            Id::B8G8R8 => &[2, 1, 0],
            Id::R16G16B16A16 => &[1, 0, 3, 2, 5, 4, 7, 6],
            _ => &[2, 1, 0, 3],
        };
        for x in 0..w as usize {
            let base = x.wrapping_mul(bytes);
            for &o in order {
                raw.push(row.get(base.wrapping_add(o)).copied().unwrap_or(0));
            }
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    if chunks.peek().is_none() {
        z.extend([1, 0, 0, 0xff, 0xff]);
    }
    while let Some(c) = chunks.next() {
        let last = chunks.peek().is_none();
        let n = c.len() as u16;
        z.push(u8::from(last));
        z.extend(n.to_le_bytes());
        z.extend((!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    z.extend(adler32(&raw).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([depth, color_type, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &ihdr);
    png_chunk(&mut out, b"IDAT", &z);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

// provenance: wine-port dlls/d3dx9_36/d3dx_helpers.c [d3dx_save_pixels_to_memory] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_save_pixels_to_memory (d3dx9's file formats).
pub(super) fn save_pixels(src: &Px, sd: &Desc, file_format: u32) -> Result<Vec<u8>, u32> {
    let dst_id = match file_format {
        D3DXIFF_DDS => {
            dds_pixel_format(sd.id).ok_or(E_NOTIMPL)?;
            Some(sd.id)
        }
        D3DXIFF_TGA => closest(TGA_FORMATS, sd.id),
        D3DXIFF_PNG => closest(PNG_FORMATS, sd.id),
        D3DXIFF_JPG => closest(JPG_FORMATS, sd.id),
        D3DXIFF_BMP | D3DXIFF_DIB => {
            if BMP_UNIMPLEMENTED.contains(&sd.id) {
                faked!(
                    "d3dx9",
                    "D3DXSaveSurfaceToFile BMP of a format Wine can't save to BMP: E_NOTIMPL (as Wine)"
                );
                return Err(E_NOTIMPL);
            }
            closest(BMP_FORMATS, sd.id)
        }
        _ => return Err(E_FAIL),
    };
    let Some(dst_id) = dst_id else {
        return Err(D3DERR_INVALIDCALL);
    };
    if dst_id != sd.id && !sd.conv_from() {
        faked!(
            "d3dx9",
            "D3DXSaveSurfaceToFile of a packed format into another: E_NOTIMPL (as Wine)"
        );
        return Err(E_NOTIMPL);
    }
    let dd = pixel::desc(dst_id);
    let mut src = src.clone();
    if file_format != D3DXIFF_DDS {
        src.size[2] = 1;
    }
    let [w, h, depth] = src.size;
    let (pitch, slice) = dd.pitch_size(w, h);

    let mut header = Vec::new();
    match file_format {
        D3DXIFF_DDS => {
            header = dds_header(dst_id, src.size);
            if dd.index() {
                let pal = src.palette.clone().unwrap_or_default();
                for i in 0..256usize {
                    header.extend(pal.get(i).copied().unwrap_or_default());
                }
            }
        }
        D3DXIFF_TGA => {
            header = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            header.extend((w as u16).to_le_bytes());
            header.extend((h as u16).to_le_bytes());
            header.push(dd.bpp.wrapping_mul(8) as u8);
            header.push(0x20 | if dst_id == Id::B8G8R8A8 { 0x08 } else { 0 });
        }
        _ => {}
    }
    let wic = !matches!(file_format, D3DXIFF_DDS | D3DXIFF_TGA);
    if w == 0 || h == 0 {
        if wic {
            // Wine: "Returning empty buffer for size 0 image" (64 bytes).
            return Ok(vec![0u8; 64]);
        }
        header.resize(header.len().saturating_add(slice as usize), 0);
        return Ok(header);
    }
    let pixels = if dst_id == sd.id && wic {
        src
    } else {
        let len = (slice as usize).saturating_mul(depth as usize);
        let mut dst = Px {
            buf: vec![0u8; len],
            off: 0,
            row_pitch: pitch,
            slice_pitch: slice,
            palette: if dd.index() {
                src.palette.clone()
            } else {
                None
            },
            size: [w, h, depth],
            rect: [0, 0, w as i32, h as i32],
        };
        pixel::load(&mut dst, &dd, &src, sd, pixel::D3DX_FILTER_NONE, 0)?;
        dst
    };
    match file_format {
        D3DXIFF_DDS | D3DXIFF_TGA => {
            header.extend_from_slice(&pixels.buf);
            Ok(header)
        }
        D3DXIFF_PNG => Ok(encode_png(&pixels, dst_id)),
        D3DXIFF_BMP | D3DXIFF_DIB => Ok(encode_bmp(&pixels, dst_id)),
        _ => {
            faked!(
                "d3dx9",
                "D3DXSaveSurfaceToFile JPG: no JPEG encoder (D3DERR_INVALIDCALL, Wine's answer without a WIC encoder)"
            );
            Err(D3DERR_INVALIDCALL)
        }
    }
}

// provenance-begin: wine-port dlls/d3dx9_36/surface.c D3DXSaveSurfaceToFileInMemory (lines 795-876) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/surface.c D3DXSaveSurfaceToFileInMemory, the file's bytes: D3DERR_INVALIDCALL for a
/// NULL surface, a format past D3DXIFF_PFM or an invalid rect; E_NOTIMPL for PPM, HDR and PFM
/// (Wine's FIXME), an unknown surface format, or an index format without a palette.
pub(super) fn save_surface(
    ctx: &mut Context,
    format: u32,
    surface: u32,
    palette: u32,
    rect: u32,
) -> Result<Vec<u8>, u32> {
    if surface == 0 || format > D3DXIFF_PFM {
        return Err(D3DERR_INVALIDCALL);
    }
    if matches!(format, D3DXIFF_HDR | D3DXIFF_PFM | D3DXIFF_PPM) {
        faked!(
            "d3dx9",
            "D3DXSaveSurfaceToFile PPM/HDR/PFM: E_NOTIMPL (as Wine)"
        );
        return Err(E_NOTIMPL);
    }
    let scratch = Scratch::new(ctx);
    let r = save_surface_locked(ctx, &scratch, format, surface, palette, rect);
    scratch.done(ctx);
    r
}

fn save_surface_locked(
    ctx: &mut Context,
    scratch: &Scratch,
    format: u32,
    surface: u32,
    palette: u32,
    rect: u32,
) -> Result<Vec<u8>, u32> {
    let desc = get_desc(ctx, scratch, surface).ok_or(D3DERR_INVALIDCALL)?;
    let Some(sd) = pixel::from_d3dformat(desc.format).map(pixel::desc) else {
        faked!(
            "d3dx9",
            "D3DXSaveSurfaceToFile of a format D3DX doesn't know: E_NOTIMPL (as Wine)"
        );
        return Err(E_NOTIMPL);
    };
    let pal = read_palette(ctx, palette);
    if pal.is_none() && sd.index() {
        faked!(
            "d3dx9",
            "D3DXSaveSurfaceToFile of an index format without a palette: E_NOTIMPL (as Wine)"
        );
        return Err(E_NOTIMPL);
    }
    let r = if rect != 0 {
        let r = read_rect(ctx, rect);
        if rect_invalid(r, desc.width, desc.height) {
            return Err(D3DERR_INVALIDCALL);
        }
        r
    } else {
        [0, 0, desc.width as i32, desc.height as i32]
    };
    let (bits, pitch) = lock_rect(ctx, scratch, surface, None, D3DLOCK_READONLY)?;
    let (off, mut px) = pixel::pixels_init(
        &sd,
        pitch,
        0,
        pal,
        [r[0] as u32, r[1] as u32, r[2] as u32, r[3] as u32, 0, 1],
    );
    let filled = fill_from_guest(ctx, &mut px, &sd, bits.wrapping_add(off));
    let saved = match filled {
        Some(()) => save_pixels(&px, &sd, format),
        None => Err(D3DERR_INVALIDCALL),
    };
    let hr = unlock(ctx, surface);
    let bytes = saved?;
    if hr != S_OK {
        return Err(hr);
    }
    Ok(bytes)
}
// provenance-end

/// HRESULT_FROM_WIN32.
pub(super) fn hresult_from_win32(e: u32) -> u32 {
    if e == 0 {
        0
    } else {
        (e & 0xffff) | 0x8007_0000
    }
}

/// Wine: dlls/d3dx9_36/util.c write_buffer_to_file: CreateFile(CREATE_ALWAYS) and WriteFile, their errors
/// as HRESULT_FROM_WIN32(GetLastError()).
pub(super) fn write_file(ctx: &mut Context, name: u32, data: &[u8]) -> u32 {
    let h = kernel32::CreateFileA(
        ctx,
        crate::Ptr::new(name),
        0x4000_0000, // GENERIC_WRITE
        0,
        crate::Ptr::new(0),
        Ok(kernel32::CreationDisposition::CREATE_ALWAYS),
        0x80, // FILE_ATTRIBUTE_NORMAL
        0,
    );
    if h.to_raw() == crate::HANDLE::invalid().to_raw() {
        return hresult_from_win32(kernel32::GetLastError(ctx));
    }
    let len = data.len() as u32;
    let buf = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, len.max(4).wrapping_add(4));
    guest::write_bytes(&mut ctx.memory, buf, data);
    let written = buf.wrapping_add(len);
    let ok = kernel32::WriteFile(
        ctx,
        h.to_raw(),
        crate::Ptr::new(buf),
        len,
        crate::Ptr::new(written),
        crate::Ptr::new(0),
    );
    let hr = if ok == 0 {
        hresult_from_win32(kernel32::GetLastError(ctx))
    } else {
        S_OK
    };
    kernel32::lock().process_heap.free(&mut ctx.memory, buf);
    kernel32::CloseHandle(ctx, h);
    hr
}

/// Wine: dlls/d3dx9_36/surface.c D3DXSaveSurfaceToFileA: D3DERR_INVALIDCALL for a NULL name; the surface
/// saved as D3DXSaveSurfaceToFileInMemory does (DDS, TGA, BMP, DIB and PNG written; JPG
/// refused, see the module comment) and written to the file.
#[win32_derive::dllexport]
pub fn D3DXSaveSurfaceToFileA(
    ctx: &mut Context,
    pDestFile: u32,
    DestFormat: u32,
    pSrcSurface: u32,
    pSrcPalette: u32,
    pSrcRect: u32,
) -> u32 {
    note("D3DXSaveSurfaceToFileA");
    if pDestFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    match save_surface(ctx, DestFormat, pSrcSurface, pSrcPalette, pSrcRect) {
        Ok(bytes) => write_file(ctx, pDestFile, &bytes),
        Err(hr) => hr,
    }
}
