// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// Texture functions after Wine's (D3DXCheckTextureRequirements' format scoring and others).
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/texture.c:
//   Copyright 2009 Tony Wasserka
//   Copyright 2010 Christian Costa
//   Copyright 2010 Owen Rudge for CodeWeavers
//   Copyright 2010 Matteo Bruni for CodeWeavers
// Wine 12.0-rc1 dlls/d3dx9_36/surface.c:
//   Copyright (C) 2009-2010 Tony Wasserka
//   Copyright (C) 2012 Józef Kucia
// Wine 12.0-rc1 dlls/d3dx9_36/volume.c:
//   Copyright 2010 Christian Costa
// Wine 12.0-rc1 dlls/d3dx9_36/core.c:
//   Copyright 2002 Raphael Junqueira
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! D3DX's texture and image-file exports, Wine's (dlls/d3dx9_36/texture.c, surface.c,
//! volume.c, core.c D3DXCreateBuffer) over image.rs (files), pixel.rs (conversion and filters)
//! and surface.rs (surface loading and saving).
//!
//! Where Wine goes through a temporary surface to reach a surface the CPU can't lock
//! (lock_surface/unlock_surface), the surface's guest copy is used: winapi's d3d9 locks every
//! surface (issue 330 tracks render targets, which GL may not take up from there).

use runtime::Context;

use super::image::{self, D3DXERR_INVALIDDATA, Image, Rtype};
use super::pixel::{self, Desc, Px};
use super::surface::{
    self, Scratch, Source, fill_from_guest, get_desc, handle_load_filter, read_palette, read_rect,
    save_pixels, write_file,
};
use super::{D3DERR_INVALIDCALL, D3DX_DEFAULT, E_FAIL, S_OK};
use crate::d3d9::{self, IDirect3DDevice9, Kind};
use crate::{com::note, guest, kernel32};

const E_NOTIMPL: u32 = 0x8000_4001;
const D3DERR_NOTAVAILABLE: u32 = 0x8876_086a;
const D3DX_DEFAULT_NONPOW2: u32 = 0xffff_fffe;
const D3DX_FROM_FILE: u32 = 0xffff_fffd;
const D3DFMT_FROM_FILE: u32 = 0xffff_fffd;
const D3DFMT_UNKNOWN: u32 = 0;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DX_FILTER_BOX: u32 = 5;
const D3DX_FILTER_DITHER: u32 = 0x0008_0000;
const D3DX9_FILTER_INVALID_BITS: u32 = 0xff80_fff8;
const D3DX_SKIP_DDS_MIP_LEVELS_SHIFT: u32 = 26;
const D3DX_SKIP_DDS_MIP_LEVELS_MASK: u32 = 0x1f;
const D3DXIFF_DDS: u32 = 4;
const D3DXIFF_PPM: u32 = 5;
const D3DXIFF_HDR: u32 = 7;
const D3DXIFF_PFM: u32 = 8;

const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DUSAGE_DEPTHSTENCIL: u32 = 2;
const D3DUSAGE_WRITEONLY: u32 = 8;
const D3DUSAGE_DONOTCLIP: u32 = 0x20;
const D3DUSAGE_POINTS: u32 = 0x40;
const D3DUSAGE_RTPATCHES: u32 = 0x80;
const D3DUSAGE_NPATCHES: u32 = 0x100;
const D3DUSAGE_DYNAMIC: u32 = 0x200;
pub(super) const D3DUSAGE_AUTOGENMIPMAP: u32 = 0x400;
const D3DPOOL_DEFAULT: u32 = 0;
const D3DPOOL_MANAGED: u32 = 1;
const D3DPOOL_SYSTEMMEM: u32 = 2;
const D3DPOOL_SCRATCH: u32 = 3;
pub(super) const D3DRTYPE_TEXTURE: u32 = 3;
const D3DRTYPE_VOLUMETEXTURE: u32 = 4;
const D3DRTYPE_CUBETEXTURE: u32 = 5;
const D3DLOCK_READONLY: u32 = 0x10;

const D3DPTEXTURECAPS_POW2: u32 = 0x2;
const D3DPTEXTURECAPS_SQUAREONLY: u32 = 0x20;
const D3DPTEXTURECAPS_CUBEMAP: u32 = 0x800;
const D3DPTEXTURECAPS_VOLUMEMAP: u32 = 0x2000;
const D3DPTEXTURECAPS_MIPVOLUMEMAP: u32 = 0x8000;
const D3DPTEXTURECAPS_MIPCUBEMAP: u32 = 0x1_0000;
const D3DPTEXTURECAPS_CUBEMAP_POW2: u32 = 0x2_0000;
const D3DPTEXTURECAPS_VOLUMEMAP_POW2: u32 = 0x4_0000;
const D3DCAPS2_DYNAMICTEXTURES: u32 = 0x2000_0000;

/// Wine: dlls/d3dx9_36/d3dx_helpers.h is_pow2.
fn is_pow2(n: u32) -> bool {
    n & n.wrapping_sub(1) == 0
}

/// Wine: dlls/d3dx9_36/d3dx9_private.h make_pow2 (1 for 0; past 2^31, x86's shift by 32).
pub(super) fn make_pow2(n: u32) -> u32 {
    if n <= 1 {
        return 1;
    }
    1u32.wrapping_shl(32u32.wrapping_sub(n.wrapping_sub(1).leading_zeros()))
}

/// D3DCAPS9 as 76 dwords (GetDeviceCaps).
struct Caps([u32; 76]);

impl Caps {
    fn get(ctx: &mut Context, device: u32) -> Option<Caps> {
        let s = Scratch::sized(ctx, 304);
        let hr = IDirect3DDevice9::GetDeviceCaps(ctx, device, s.addr());
        let c: [u32; 76] = ctx.memory.read(s.addr());
        s.done(ctx);
        (hr == S_OK).then_some(Caps(c))
    }
    fn caps2(&self) -> u32 {
        self.0[3]
    }
    fn texture_caps(&self) -> u32 {
        self.0[15]
    }
    fn max_width(&self) -> u32 {
        self.0[22]
    }
    fn max_height(&self) -> u32 {
        self.0[23]
    }
    fn max_volume_extent(&self) -> u32 {
        self.0[24]
    }
}

fn check_device_format(ctx: &mut Context, usage: u32, rtype: u32, format: u32) -> bool {
    // Adapter 0, HAL, the X8R8G8B8 desktop (winapi's d3d9 answers by format alone).
    d3d9::IDirect3D9::CheckDeviceFormat(ctx, 0, 0, 1, 22, usage, rtype, format) == S_OK
}

// provenance: wine-data dlls/d3dx9_36/texture.c get_replacement_format (lines 165-191) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c get_replacement_format.
fn replacement_format(format: u32) -> u32 {
    const DXT: [u32; 5] = [
        u32::from_le_bytes(*b"DXT1"),
        u32::from_le_bytes(*b"DXT2"),
        u32::from_le_bytes(*b"DXT3"),
        u32::from_le_bytes(*b"DXT4"),
        u32::from_le_bytes(*b"DXT5"),
    ];
    match format {
        50 => 22,  // L8 -> X8R8G8B8
        51 => 21,  // A8L8 -> A8R8G8B8
        52 => 26,  // A4L4 -> A4R4G4B4
        81 => 36,  // L16 -> A16B16G16R16
        117 => 62, // CxV8U8 -> X8L8V8U8
        f if DXT.contains(&f) => D3DFMT_A8R8G8B8,
        f => f,
    }
}

// provenance: wine-data dlls/d3dx9_36/texture.c get_alpha_replacement_format (lines 540-572) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c get_alpha_replacement_format.
fn alpha_replacement_format(format: u32) -> u32 {
    match format {
        22 => 21, // X8R8G8B8 -> A8R8G8B8
        24 => 25, // X1R5G5B5 -> A1R5G5B5
        30 => 26, // X4R4G4B4 -> A4R4G4B4
        33 => 32, // X8B8G8R8 -> A8B8G8R8
        50 => 51, // L8 -> A8L8
        f => f,
    }
}

// provenance: wine-port dlls/d3dx9_36/texture.c [D3DXCheckTextureRequirements] (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c check_texture_requirements. The arguments are the
/// pointers' values (None: NULL), updated in place as Wine writes them back.
#[allow(clippy::too_many_arguments)]
pub(super) fn check_texture_requirements(
    ctx: &mut Context,
    device: u32,
    width: &mut Option<u32>,
    height: &mut Option<u32>,
    miplevels: &mut Option<u32>,
    usage: u32,
    format: &mut Option<u32>,
    pool: u32,
    rtype: u32,
) -> Result<(), u32> {
    let mut w = width.filter(|v| *v != 0).unwrap_or(1);
    let mut h = height.filter(|v| *v != 0).unwrap_or(1);
    if device == 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let usage = if usage == D3DX_DEFAULT { 0 } else { usage };
    if usage
        & (D3DUSAGE_WRITEONLY
            | D3DUSAGE_DONOTCLIP
            | D3DUSAGE_POINTS
            | D3DUSAGE_RTPATCHES
            | D3DUSAGE_NPATCHES)
        != 0
    {
        return Err(D3DERR_INVALIDCALL);
    }
    if !matches!(
        pool,
        D3DPOOL_DEFAULT | D3DPOOL_MANAGED | D3DPOOL_SYSTEMMEM | D3DPOOL_SCRATCH
    ) {
        return Err(D3DERR_INVALIDCALL);
    }
    let mut used = format.unwrap_or(D3DFMT_UNKNOWN);
    if used == D3DFMT_UNKNOWN || used == D3DX_DEFAULT {
        used = D3DFMT_A8R8G8B8;
    }
    let mut fmt = pixel::from_d3dformat(used).map(pixel::desc);
    if !check_device_format(ctx, usage, rtype, used) {
        // Look for a fallback: the best scored format the device takes.
        let Some(_) = fmt else {
            // Wine: "Pixel format %x not handled" (with CheckDeviceFormat's failure).
            return Err(D3DERR_NOTAVAILABLE);
        };
        let want = pixel::from_d3dformat(replacement_format(used))
            .map(pixel::desc)
            .ok_or(D3DERR_NOTAVAILABLE)?;
        let allow_24 = want.bpp == 3;
        let nz = |b: u8| i32::from(b != 0);
        let channels = want.bits.iter().map(|b| nz(*b)).sum::<i32>();
        let mut best: Option<(i32, u32, Desc)> = None;
        for id in pixel::ALL {
            let cur = pixel::desc(*id);
            let cur_channels = cur.bits.iter().map(|b| nz(*b)).sum::<i32>();
            let Some(cur_format) = pixel::to_d3dformat(*id) else {
                continue;
            };
            if cur_channels < channels || (cur.bpp == 3 && !allow_24) {
                continue;
            }
            if !check_device_format(ctx, usage, rtype, cur_format) {
                continue;
            }
            let mut score = 512i32.wrapping_mul(i32::from(pixel::types_match(&cur, &want)));
            score = score.wrapping_sub(32i32.wrapping_mul(cur_channels.wrapping_sub(channels)));
            for j in 0..4 {
                let diff = i32::from(cur.bits.get(j).copied().unwrap_or(0))
                    .wrapping_sub(i32::from(want.bits.get(j).copied().unwrap_or(0)));
                let d = if diff < 0 {
                    diff.wrapping_neg().wrapping_mul(8)
                } else {
                    diff
                };
                score = score.wrapping_sub(d.wrapping_mul(if j == 0 { 1 } else { 2 }));
            }
            if best.is_none_or(|(s, _, _)| score > s) {
                best = Some((score, cur_format, cur));
            }
        }
        let (_, f, d) = best.ok_or(D3DERR_NOTAVAILABLE)?;
        used = f;
        fmt = Some(d);
    }
    let caps = Caps::get(ctx, device).ok_or(D3DERR_INVALIDCALL)?;
    if w == D3DX_DEFAULT && h == D3DX_DEFAULT {
        w = 256;
        h = 256;
    } else if w == D3DX_DEFAULT {
        w = if height.is_some() { h } else { 256 };
    } else if h == D3DX_DEFAULT {
        h = if width.is_some() { w } else { 256 };
    }
    // A format D3DX doesn't know (that the device takes) has 1x1 blocks here; Wine reads a
    // NULL descriptor.
    let (bw, bh) = fmt.map_or((1, 1), |d| (d.bw, d.bh));
    if w & bw.wrapping_sub(1) != 0 {
        w = w.wrapping_add(bw) & !bw.wrapping_sub(1);
    }
    if h & bh.wrapping_sub(1) != 0 {
        h = h.wrapping_add(bh) & !bh.wrapping_sub(1);
    }
    let tc = caps.texture_caps();
    if tc & D3DPTEXTURECAPS_POW2 != 0 && !is_pow2(w) {
        w = make_pow2(w);
    }
    w = w.min(caps.max_width());
    if tc & D3DPTEXTURECAPS_POW2 != 0 && !is_pow2(h) {
        h = make_pow2(h);
    }
    h = h.min(caps.max_height());
    if tc & D3DPTEXTURECAPS_SQUAREONLY != 0 {
        let m = w.max(h);
        w = m;
        h = m;
    }
    let had_size = width.is_some() || height.is_some();
    if width.is_some() {
        *width = Some(w);
    }
    if height.is_some() {
        *height = Some(h);
    }
    if let Some(m) = miplevels.as_mut() {
        if usage & D3DUSAGE_AUTOGENMIPMAP != 0 {
            if *m > 1 {
                *m = 0;
            }
        } else {
            let max = if had_size {
                32u32.wrapping_sub(w.max(h).leading_zeros()).max(1)
            } else {
                9 // a 256x256 texture's levels
            };
            if *m == 0 || *m > max {
                *m = max;
            }
        }
    }
    if used == D3DFMT_UNKNOWN {
        return Err(D3DERR_NOTAVAILABLE);
    }
    if format.is_some() {
        *format = Some(used);
    }
    Ok(())
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXCheckCubeTextureRequirements (lines 415-449) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c D3DXCheckCubeTextureRequirements.
fn check_cube_requirements(
    ctx: &mut Context,
    device: u32,
    size: &mut Option<u32>,
    miplevels: &mut Option<u32>,
    usage: u32,
    format: &mut Option<u32>,
    pool: u32,
) -> Result<(), u32> {
    let mut s = size.filter(|v| *v != 0).unwrap_or(256);
    if s == D3DX_DEFAULT {
        s = 256;
    }
    if device == 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let caps = Caps::get(ctx, device).ok_or(D3DERR_INVALIDCALL)?;
    let tc = caps.texture_caps();
    if tc & D3DPTEXTURECAPS_CUBEMAP == 0 {
        return Err(D3DERR_NOTAVAILABLE);
    }
    if tc & D3DPTEXTURECAPS_CUBEMAP_POW2 != 0 && !is_pow2(s) {
        s = make_pow2(s);
    }
    let (mut sw, mut sh) = (Some(s), Some(s));
    let r = check_texture_requirements(
        ctx,
        device,
        &mut sw,
        &mut sh,
        miplevels,
        usage,
        format,
        pool,
        D3DRTYPE_CUBETEXTURE,
    );
    // Wine passes &s for both: the height's write lands last.
    s = sh.unwrap_or(s);
    if tc & D3DPTEXTURECAPS_MIPCUBEMAP == 0
        && let Some(m) = miplevels.as_mut()
    {
        *m = 1;
    }
    if size.is_some() {
        *size = Some(s);
    }
    r
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXCheckVolumeTextureRequirements (lines 451-521) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c D3DXCheckVolumeTextureRequirements.
#[allow(clippy::too_many_arguments)]
fn check_volume_requirements(
    ctx: &mut Context,
    device: u32,
    width: &mut Option<u32>,
    height: &mut Option<u32>,
    depth: &mut Option<u32>,
    miplevels: &mut Option<u32>,
    usage: u32,
    format: &mut Option<u32>,
    pool: u32,
) -> Result<(), u32> {
    let mut w = Some(width.unwrap_or(D3DX_DEFAULT));
    let mut h = Some(height.unwrap_or(D3DX_DEFAULT));
    let mut d = depth.filter(|v| *v != 0).unwrap_or(1);
    if device == 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let caps = Caps::get(ctx, device).ok_or(D3DERR_INVALIDCALL)?;
    let tc = caps.texture_caps();
    if tc & D3DPTEXTURECAPS_VOLUMEMAP == 0 {
        return Err(D3DERR_NOTAVAILABLE);
    }
    let r = check_texture_requirements(
        ctx,
        device,
        &mut w,
        &mut h,
        &mut None,
        usage,
        format,
        pool,
        D3DRTYPE_VOLUMETEXTURE,
    );
    let (mut w, mut h) = (w.unwrap_or(1), h.unwrap_or(1));
    if d == D3DX_DEFAULT {
        d = 1;
    }
    if tc & D3DPTEXTURECAPS_VOLUMEMAP_POW2 != 0 && (!is_pow2(w) || !is_pow2(h) || !is_pow2(d)) {
        w = make_pow2(w);
        h = make_pow2(h);
        d = make_pow2(d);
    }
    let max = caps.max_volume_extent();
    w = w.min(max);
    h = h.min(max);
    d = d.min(max);
    if let Some(m) = miplevels.as_mut() {
        if tc & D3DPTEXTURECAPS_MIPVOLUMEMAP == 0 {
            *m = 1;
        } else if usage & D3DUSAGE_AUTOGENMIPMAP != 0 {
            if *m > 1 {
                *m = 0;
            }
        } else {
            let mx = 32u32.wrapping_sub(w.max(h).max(d).leading_zeros()).max(1);
            if *m == 0 || *m > mx {
                *m = mx;
            }
        }
    }
    if width.is_some() {
        *width = Some(w);
    }
    if height.is_some() {
        *height = Some(h);
    }
    if depth.is_some() {
        *depth = Some(d);
    }
    r
}

/// The new object's interface pointer from a create call writing it to guest memory.
fn created(ctx: &mut Context, f: impl FnOnce(&mut Context, u32) -> u32) -> Result<u32, u32> {
    let s = Scratch::new(ctx);
    ctx.memory.write::<u32>(s.addr(), 0);
    let hr = f(ctx, s.addr());
    let obj: u32 = ctx.memory.read(s.addr());
    s.done(ctx);
    if hr == S_OK { Ok(obj) } else { Err(hr) }
}

/// Wine: dlls/d3dx9_36/texture.c D3DXCreateTexture (check_texture_requirements, then the
/// device's CreateTexture).
#[allow(clippy::too_many_arguments)]
fn create_texture(
    ctx: &mut Context,
    device: u32,
    width: u32,
    height: u32,
    miplevels: u32,
    usage: u32,
    format: u32,
    pool: u32,
) -> Result<u32, u32> {
    let (mut w, mut h, mut m, mut f) = (Some(width), Some(height), Some(miplevels), Some(format));
    check_texture_requirements(
        ctx,
        device,
        &mut w,
        &mut h,
        &mut m,
        usage,
        &mut f,
        pool,
        D3DRTYPE_TEXTURE,
    )?;
    let (w, h, m, f) = (
        w.unwrap_or(1),
        h.unwrap_or(1),
        m.unwrap_or(1),
        f.unwrap_or(0),
    );
    created(ctx, |ctx, out| {
        IDirect3DDevice9::CreateTexture(ctx, device, w, h, m, usage, f, pool, out, 0)
    })
}

/// Wine: dlls/d3dx9_36/texture.c D3DXCreateCubeTexture.
fn create_cube_texture(
    ctx: &mut Context,
    device: u32,
    size: u32,
    miplevels: u32,
    usage: u32,
    format: u32,
    pool: u32,
) -> Result<u32, u32> {
    let (mut s, mut m, mut f) = (Some(size), Some(miplevels), Some(format));
    check_cube_requirements(ctx, device, &mut s, &mut m, usage, &mut f, pool)?;
    let (s, m, f) = (s.unwrap_or(1), m.unwrap_or(1), f.unwrap_or(0));
    created(ctx, |ctx, out| {
        IDirect3DDevice9::CreateCubeTexture(ctx, device, s, m, usage, f, pool, out, 0)
    })
}

/// Wine: dlls/d3dx9_36/texture.c D3DXCreateVolumeTexture.
#[allow(clippy::too_many_arguments)]
fn create_volume_texture(
    ctx: &mut Context,
    device: u32,
    width: u32,
    height: u32,
    depth: u32,
    miplevels: u32,
    usage: u32,
    format: u32,
    pool: u32,
) -> Result<u32, u32> {
    let (mut w, mut h, mut d, mut m, mut f) = (
        Some(width),
        Some(height),
        Some(depth),
        Some(miplevels),
        Some(format),
    );
    check_volume_requirements(
        ctx, device, &mut w, &mut h, &mut d, &mut m, usage, &mut f, pool,
    )?;
    let (w, h, d, m, f) = (
        w.unwrap_or(1),
        h.unwrap_or(1),
        d.unwrap_or(1),
        m.unwrap_or(1),
        f.unwrap_or(0),
    );
    created(ctx, |ctx, out| {
        IDirect3DDevice9::CreateVolumeTexture(ctx, device, w, h, d, m, usage, f, pool, out, 0)
    })
}

/// HRESULT D3DXCreateVolumeTexture(device, width, height, depth, miplevels, usage, format,
/// pool, texture). Wine: dlls/d3dx9_36/texture.c D3DXCreateVolumeTexture:
/// D3DERR_INVALIDCALL for a NULL device or out pointer; the sizes, levels and format fixed up
/// by D3DXCheckVolumeTextureRequirements; then the device's CreateVolumeTexture.
#[win32_derive::dllexport]
pub fn D3DXCreateVolumeTexture(
    ctx: &mut Context,
    pDevice: u32,
    Width: u32,
    Height: u32,
    Depth: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    ppVolumeTexture: u32,
) -> u32 {
    note("D3DXCreateVolumeTexture");
    if pDevice == 0 || ppVolumeTexture == 0 {
        return D3DERR_INVALIDCALL;
    }
    match create_volume_texture(
        ctx, pDevice, Width, Height, Depth, MipLevels, Usage, Format, Pool,
    ) {
        Ok(t) => {
            ctx.memory.write::<u32>(ppVolumeTexture, t);
            S_OK
        }
        Err(hr) => hr,
    }
}

/// A texture's object (kind, children: level surfaces or volumes, cube face-major).
fn object(tex: u32) -> Option<d3d9::Object> {
    d3d9::lock().objects.get(&tex).cloned()
}

/// The texture's level count and its faces (6 for a cube).
fn levels(o: &d3d9::Object) -> (u32, u32) {
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    (
        (o.children.len() as u32).checked_div(faces).unwrap_or(0),
        faces,
    )
}

/// Level `level` of face `face` (a surface, or a volume texture's volume).
fn sub(o: &d3d9::Object, face: u32, level: u32) -> Option<u32> {
    let (n, faces) = levels(o);
    if face >= faces || level >= n {
        return None;
    }
    o.children
        .get(face.wrapping_mul(n).wrapping_add(level) as usize)
        .copied()
}

/// D3DVOLUME_DESC { Format, Type, Usage, Pool, Width, Height, Depth } of a volume.
fn volume_desc(ctx: &mut Context, volume: u32) -> Option<[u32; 7]> {
    let s = Scratch::new(ctx);
    let hr = d3d9::IDirect3DVolume9::GetDesc(ctx, volume, s.addr());
    let d: [u32; 7] = ctx.memory.read(s.addr());
    s.done(ctx);
    (hr == S_OK).then_some(d)
}

/// LockBox of `bx` (None: all of it): (RowPitch, SlicePitch, pBits).
fn lock_box(ctx: &mut Context, volume: u32, bx: Option<[u32; 6]>) -> Result<[u32; 3], u32> {
    let s = Scratch::new(ctx);
    let bp = s.addr().wrapping_add(16);
    let p = match bx {
        Some(b) => {
            ctx.memory.write(bp, b);
            bp
        }
        None => 0,
    };
    let hr = d3d9::IDirect3DVolume9::LockBox(ctx, volume, s.addr(), p, 0);
    let r: [u32; 3] = ctx.memory.read(s.addr());
    s.done(ctx);
    if hr == S_OK { Ok(r) } else { Err(hr) }
}

/// Pixels of a locked surface or volume level of `size` at `bits`, the whole of it as the
/// destination rect.
fn locked_px(
    ctx: &Context,
    d: &Desc,
    bits: u32,
    row_pitch: u32,
    slice_pitch: u32,
    size: [u32; 3],
    palette: Option<Vec<[u8; 4]>>,
) -> Option<Px> {
    let mut px = Px {
        buf: Vec::new(),
        off: 0,
        row_pitch,
        slice_pitch: if slice_pitch == 0 {
            row_pitch.wrapping_mul(size[1].div_ceil(d.bh.max(1)))
        } else {
            slice_pitch
        },
        palette,
        size,
        rect: [0, 0, size[0] as i32, size[1] as i32],
    };
    fill_from_guest(ctx, &mut px, d, bits)?;
    Some(px)
}

/// A texture loader's image that can't be held in a 32-bit process (the decoder's or a
/// level's E_OUTOFMEMORY): D3DXERR_INVALIDDATA, as D3DXLoadSurfaceFromFileInMemory answers in
/// Microsoft's d3dx9_27 (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt).
fn oom_is_invalid_data(e: u32) -> u32 {
    // A decoder's failure (WINCODEC_ERR_*, facility 0x898; E_FAIL from a truncated JPEG or a
    // PNG without PLTE) is D3DXERR_INVALIDDATA, as D3DXLoadSurfaceFromFileInMemory answers
    // (Microsoft's probe: jpeg.LoadSurface 0x88760b59; Wine: d3dx_image_init's callers).
    if e & 0xffff_0000 == 0x8898_0000 || e == E_FAIL {
        return D3DXERR_INVALIDDATA;
    }
    if e == super::pixel::E_OUTOFMEMORY {
        crate::faked::faked!(
            "d3dx9",
            "D3DXCreate*TextureFromFile*: an image too large for a 32-bit process is D3DXERR_INVALIDDATA as D3DXLoadSurfaceFromFileInMemory answers (the texture loaders not probed against Microsoft's)"
        );
        D3DXERR_INVALIDDATA
    } else {
        e
    }
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileInMemoryEx level loop (lines ~668-695) and the cube/volume equivalents (LGPL-2.1-or-later)
/// Load image level `mip` (of every face) into the texture's level `mip`: Wine's loop in
/// D3DXCreate*TextureFromFileInMemoryEx (d3dx_load_pixels_from_pixels of the whole level).
fn load_level(
    ctx: &mut Context,
    o: &d3d9::Object,
    img: &Image,
    mip: u32,
    palette: Option<Vec<[u8; 4]>>,
    filter: u32,
    color_key: u32,
) -> Result<(), u32> {
    let (_, faces) = levels(o);
    let dd = pixel::from_d3dformat(o.format)
        .map(pixel::desc)
        .ok_or(E_NOTIMPL)?;
    let sd = pixel::desc(img.format);
    for face in 0..faces {
        let src = img.pixels(face, mip).map_err(oom_is_invalid_data)?;
        let level = sub(o, face, mip).ok_or(D3DERR_INVALIDCALL)?;
        let lo = d3d9::lock()
            .objects
            .get(&level)
            .cloned()
            .ok_or(D3DERR_INVALIDCALL)?;
        let size = [lo.width, lo.height, lo.depth.max(1)];
        let (bits, row, slice) = if lo.kind == Some(Kind::Volume) {
            let [row, slice, bits] = lock_box(ctx, level, None)?;
            (bits, row, slice)
        } else {
            let s = Scratch::new(ctx);
            let r = surface::lock_rect(ctx, &s, level, None, 0);
            s.done(ctx);
            let (bits, pitch) = r?;
            (bits, pitch, 0)
        };
        let unlock = |ctx: &mut Context| {
            if lo.kind == Some(Kind::Volume) {
                d3d9::IDirect3DVolume9::UnlockBox(ctx, level)
            } else {
                d3d9::IDirect3DSurface9::UnlockRect(ctx, level)
            }
        };
        let Some(mut dst) = locked_px(ctx, &dd, bits, row, slice, size, palette.clone()) else {
            unlock(ctx);
            return Err(D3DERR_INVALIDCALL);
        };
        let r = pixel::load(&mut dst, &dd, &src, &sd, filter, color_key);
        if r.is_ok() {
            guest::write_bytes(&mut ctx.memory, bits, &dst.buf);
        }
        unlock(ctx);
        r.map_err(oom_is_invalid_data)?;
    }
    Ok(())
}

// provenance: wine-port dlls/d3dx9_36/texture.c d3dx9_get_mip_filter_value (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c d3dx9_get_mip_filter_value: (filter, skipped DDS levels).
fn mip_filter_value(mip_filter: u32) -> (u32, u32) {
    let mut filter = if mip_filter == D3DX_DEFAULT {
        D3DX_FILTER_BOX
    } else {
        mip_filter & !D3DX9_FILTER_INVALID_BITS
    };
    let skip = if mip_filter != D3DX_DEFAULT {
        (mip_filter >> D3DX_SKIP_DDS_MIP_LEVELS_SHIFT) & D3DX_SKIP_DDS_MIP_LEVELS_MASK
    } else {
        0
    };
    if filter & 7 == 0 || filter & 7 > D3DX_FILTER_BOX {
        filter = (filter & 0x007f_0000) | D3DX_FILTER_BOX;
    }
    (filter, skip)
}

/// The kind of texture a file makes.
#[derive(Clone, Copy, PartialEq)]
enum TexKind {
    Texture,
    Cube,
    Volume,
}

/// The arguments the three D3DXCreate*TextureFromFileInMemoryEx share. `size` is (width,
/// height, depth); a cube's size is its width.
struct FromFile {
    device: u32,
    size: [u32; 3],
    miplevels: u32,
    usage: u32,
    format: u32,
    pool: u32,
    filter: u32,
    mip_filter: u32,
    color_key: u32,
    palette: u32,
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileInMemoryEx (lines 574-731), D3DXCreateCubeTextureFromFileInMemoryEx, D3DXCreateVolumeTextureFromFileInMemoryEx (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileInMemoryEx,
/// D3DXCreateCubeTextureFromFileInMemoryEx and D3DXCreateVolumeTextureFromFileInMemoryEx
/// after their NULL checks: the texture and the file's D3DXIMAGE_INFO.
fn texture_from_file(
    ctx: &mut Context,
    kind: TexKind,
    data: &[u8],
    a: &FromFile,
) -> Result<(u32, image::Info), u32> {
    let filter = handle_load_filter(a.filter)?;
    let (mip_filter, skip) = mip_filter_value(a.mip_filter);
    // A file too large to decode in a 32-bit process: D3DXERR_INVALIDDATA, not the decoder's
    // E_OUTOFMEMORY. Microsoft's d3dx9_27 answers so for D3DXLoadSurfaceFromFileInMemory
    // (tools/wineprobe/d3dx9_image_huge.ms-d3dx9_27.txt); the texture loaders share its
    // image code, but this probe doesn't call them (faked! in oom_is_invalid_data).
    let img = image::init(data, skip, false).map_err(oom_is_invalid_data)?;
    let info = img.info().ok_or(D3DXERR_INVALIDDATA)?;
    let [iw, ih, id, imips, iformat, irtype, _] = info;
    if kind == TexKind::Cube && irtype != Rtype::Cube as u32 {
        return Err(E_FAIL);
    }
    let dim = |v: u32, file: u32| {
        if v == 0 || v == D3DX_DEFAULT_NONPOW2 || v == D3DX_FROM_FILE || v == D3DX_DEFAULT {
            if v == D3DX_DEFAULT {
                make_pow2(file)
            } else {
                file
            }
        } else {
            v
        }
    };
    let mut size = a.size;
    if kind == TexKind::Cube {
        let s = size[0];
        size[0] = if s == 0 || s == D3DX_DEFAULT_NONPOW2 || s == D3DX_FROM_FILE {
            iw.max(ih)
        } else if s == D3DX_DEFAULT {
            make_pow2(iw.max(ih))
        } else {
            s
        };
    } else {
        size[0] = dim(size[0], iw);
        size[1] = dim(size[1], ih);
        if kind == TexKind::Volume {
            size[2] = dim(size[2], id);
        }
    }
    let format_specified = a.format != D3DFMT_UNKNOWN && a.format != D3DX_DEFAULT;
    let mut format = a.format;
    if format == D3DFMT_FROM_FILE || format == D3DFMT_UNKNOWN || format == D3DX_DEFAULT {
        format = iformat;
    }
    let mut mips = if a.miplevels == D3DX_FROM_FILE {
        imips
    } else {
        a.miplevels
    };
    {
        let (mut w, mut h, mut d, mut m, mut f) = (
            Some(size[0]),
            Some(size[1]),
            Some(size[2]),
            Some(mips),
            Some(format),
        );
        match kind {
            TexKind::Texture => check_texture_requirements(
                ctx,
                a.device,
                &mut w,
                &mut h,
                &mut m,
                a.usage,
                &mut f,
                a.pool,
                D3DRTYPE_TEXTURE,
            )?,
            TexKind::Cube => {
                check_cube_requirements(ctx, a.device, &mut w, &mut m, a.usage, &mut f, a.pool)?
            }
            TexKind::Volume => check_volume_requirements(
                ctx, a.device, &mut w, &mut h, &mut d, &mut m, a.usage, &mut f, a.pool,
            )?,
        }
        size = [w.unwrap_or(1), h.unwrap_or(1), d.unwrap_or(1)];
        mips = m.unwrap_or(1);
        format = f.unwrap_or(0);
    }
    if a.color_key != 0 && !format_specified {
        format = alpha_replacement_format(format);
    }
    let caps = Caps::get(ctx, a.device).ok_or(D3DERR_INVALIDCALL)?;
    let dynamic = caps.caps2() & D3DCAPS2_DYNAMICTEXTURES != 0 && a.usage & D3DUSAGE_DYNAMIC != 0;
    let make = |ctx: &mut Context, usage: u32, pool: u32| match kind {
        TexKind::Texture => {
            create_texture(ctx, a.device, size[0], size[1], mips, usage, format, pool)
        }
        TexKind::Cube => create_cube_texture(ctx, a.device, size[0], mips, usage, format, pool),
        TexKind::Volume => create_volume_texture(
            ctx, a.device, size[0], size[1], size[2], mips, usage, format, pool,
        ),
    };
    let staging = a.pool == D3DPOOL_DEFAULT && !dynamic;
    let tex = if staging {
        make(ctx, 0, D3DPOOL_SYSTEMMEM)?
    } else {
        make(ctx, a.usage, a.pool)?
    };
    let fail = |ctx: &mut Context, hr: u32| {
        d3d9::release(ctx, tex);
        Err(hr)
    };
    let Some(o) = object(tex) else {
        return fail(ctx, D3DERR_INVALIDCALL);
    };
    let palette = read_palette(ctx, a.palette);
    let loaded = imips.min(levels(&o).0);
    for i in 0..loaded {
        if let Err(hr) = load_level(ctx, &o, &img, i, palette.clone(), filter, a.color_key) {
            return fail(ctx, hr);
        }
    }
    let hr = filter_texture(ctx, tex, a.palette, loaded.wrapping_sub(1), mip_filter);
    if hr != S_OK {
        return fail(ctx, hr);
    }
    if staging {
        let real = match make(ctx, a.usage, a.pool) {
            Ok(t) => t,
            Err(hr) => return fail(ctx, hr),
        };
        IDirect3DDevice9::UpdateTexture(ctx, a.device, tex, real);
        d3d9::release(ctx, tex);
        return Ok((real, info));
    }
    Ok((tex, info))
}

/// The guest bytes of a file in memory (None when they aren't guest memory: Wine faults).
fn file_bytes(ctx: &Context, data: u32, size: u32) -> Option<Vec<u8>> {
    guest::bytes(&ctx.memory, data, size as usize).map(<[u8]>::to_vec)
}

/// Write a D3DXIMAGE_INFO to the guest when asked for.
fn put_info(ctx: &mut Context, p: u32, info: &image::Info) {
    if p != 0 {
        ctx.memory.write::<image::Info>(p, *info);
    }
}

// provenance-begin: wine-informed dlls/d3dx9_36/texture.c, surface.c exports (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The shared tail of the texture-from-file exports: the NULL checks, the file, the texture
/// written out (NULL on failure, as Wine clears it first).
#[allow(clippy::too_many_arguments)]
fn texture_export(
    ctx: &mut Context,
    kind: TexKind,
    data: u32,
    data_size: u32,
    a: &FromFile,
    info: u32,
    out: u32,
) -> u32 {
    if a.device == 0 || out == 0 || data == 0 || data_size == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(bytes) = file_bytes(ctx, data, data_size) else {
        return D3DERR_INVALIDCALL;
    };
    texture_from_bytes(ctx, kind, &bytes, a, info, out)
}

fn texture_from_bytes(
    ctx: &mut Context,
    kind: TexKind,
    bytes: &[u8],
    a: &FromFile,
    info: u32,
    out: u32,
) -> u32 {
    if handle_load_filter(a.filter).is_ok() {
        ctx.memory.write::<u32>(out, 0);
    }
    match texture_from_file(ctx, kind, bytes, a) {
        Ok((tex, i)) => {
            ctx.memory.write::<u32>(out, tex);
            put_info(ctx, info, &i);
            S_OK
        }
        Err(hr) => hr,
    }
}

/// HRESULT D3DXCreateTextureFromFileInMemoryEx(device, data, size, width, height, miplevels,
/// usage, format, pool, filter, mipfilter, colorkey, srcinfo, palette, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileInMemoryEx: D3DERR_INVALIDCALL for NULL
/// arguments or an invalid filter; the file's errors (D3DXERR_INVALIDDATA, E_NOTIMPL for
/// PPM/HDR/PFM); D3DX_DEFAULT sizes rounded up to powers of two, D3DX_DEFAULT_NONPOW2 and
/// D3DX_FROM_FILE the file's; the format and levels fixed up as D3DXCheckTextureRequirements
/// does; DDS mip levels loaded, the rest filtered (D3DX_DEFAULT: TRIANGLE | DITHER for the
/// image, BOX for the mips); a D3DPOOL_DEFAULT texture filled through a SYSTEMMEM one.
#[win32_derive::dllexport]
pub fn D3DXCreateTextureFromFileInMemoryEx(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    Width: u32,
    Height: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppTexture: u32,
) -> u32 {
    note("D3DXCreateTextureFromFileInMemoryEx");
    let a = FromFile {
        device: pDevice,
        size: [Width, Height, 1],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_export(
        ctx,
        TexKind::Texture,
        pSrcData,
        SrcDataSize,
        &a,
        pSrcInfo,
        ppTexture,
    )
}

fn defaults(device: u32, depth: u32) -> FromFile {
    FromFile {
        device,
        size: [D3DX_DEFAULT, D3DX_DEFAULT, depth],
        miplevels: D3DX_DEFAULT,
        usage: 0,
        format: D3DFMT_UNKNOWN,
        pool: D3DPOOL_MANAGED,
        filter: D3DX_DEFAULT,
        mip_filter: D3DX_DEFAULT,
        color_key: 0,
        palette: 0,
    }
}

/// HRESULT D3DXCreateTextureFromFileInMemory(device, data, size, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileInMemory: the Ex function with
/// D3DX_DEFAULT sizes, levels and filters, D3DFMT_UNKNOWN and D3DPOOL_MANAGED.
#[win32_derive::dllexport]
pub fn D3DXCreateTextureFromFileInMemory(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    ppTexture: u32,
) -> u32 {
    note("D3DXCreateTextureFromFileInMemory");
    let a = defaults(pDevice, 1);
    texture_export(
        ctx,
        TexKind::Texture,
        pSrcData,
        SrcDataSize,
        &a,
        0,
        ppTexture,
    )
}

/// HRESULT D3DXCreateCubeTextureFromFileInMemoryEx(device, data, size, edge, miplevels, usage,
/// format, pool, filter, mipfilter, colorkey, srcinfo, palette, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateCubeTextureFromFileInMemoryEx: as the 2D one, E_FAIL for
/// a file that isn't a cube map; the edge from the file's larger side.
#[win32_derive::dllexport]
pub fn D3DXCreateCubeTextureFromFileInMemoryEx(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    Size: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppCubeTexture: u32,
) -> u32 {
    note("D3DXCreateCubeTextureFromFileInMemoryEx");
    let a = FromFile {
        device: pDevice,
        size: [Size, Size, 1],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_export(
        ctx,
        TexKind::Cube,
        pSrcData,
        SrcDataSize,
        &a,
        pSrcInfo,
        ppCubeTexture,
    )
}

/// HRESULT D3DXCreateCubeTextureFromFileInMemory(device, data, size, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateCubeTextureFromFileInMemory: the Ex function with
/// D3DX_DEFAULT size, 0 levels (all), D3DFMT_UNKNOWN, D3DPOOL_MANAGED, D3DX_DEFAULT filters.
#[win32_derive::dllexport]
pub fn D3DXCreateCubeTextureFromFileInMemory(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    ppCubeTexture: u32,
) -> u32 {
    note("D3DXCreateCubeTextureFromFileInMemory");
    let mut a = defaults(pDevice, 1);
    a.miplevels = 0;
    texture_export(
        ctx,
        TexKind::Cube,
        pSrcData,
        SrcDataSize,
        &a,
        0,
        ppCubeTexture,
    )
}

/// HRESULT D3DXCreateVolumeTextureFromFileInMemoryEx(device, data, size, width, height,
/// depth, miplevels, usage, format, pool, filter, mipfilter, colorkey, srcinfo, palette,
/// texture). Wine: dlls/d3dx9_36/texture.c D3DXCreateVolumeTextureFromFileInMemoryEx: as the
/// 2D one with a depth.
#[win32_derive::dllexport]
pub fn D3DXCreateVolumeTextureFromFileInMemoryEx(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    Width: u32,
    Height: u32,
    Depth: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppVolumeTexture: u32,
) -> u32 {
    note("D3DXCreateVolumeTextureFromFileInMemoryEx");
    let a = FromFile {
        device: pDevice,
        size: [Width, Height, Depth],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_export(
        ctx,
        TexKind::Volume,
        pSrcData,
        SrcDataSize,
        &a,
        pSrcInfo,
        ppVolumeTexture,
    )
}

/// HRESULT D3DXCreateVolumeTextureFromFileInMemory(device, data, size, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateVolumeTextureFromFileInMemory: the Ex function with
/// D3DX_DEFAULT sizes, levels and filters.
#[win32_derive::dllexport]
pub fn D3DXCreateVolumeTextureFromFileInMemory(
    ctx: &mut Context,
    pDevice: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    ppVolumeTexture: u32,
) -> u32 {
    note("D3DXCreateVolumeTextureFromFileInMemory");
    let a = defaults(pDevice, D3DX_DEFAULT);
    texture_export(
        ctx,
        TexKind::Volume,
        pSrcData,
        SrcDataSize,
        &a,
        0,
        ppVolumeTexture,
    )
}

/// Wine: dlls/d3dx9_36/util.c map_view_of_file: the file's bytes (CreateFile, GetFileSize,
/// a mapping); Err(HRESULT_FROM_WIN32(GetLastError())) on failure. An empty file can't be
/// mapped (CreateFileMapping fails), as in Wine.
fn read_file(ctx: &mut Context, name: u32) -> Result<Vec<u8>, u32> {
    read_file_ex(ctx, name, false)
}

/// read_file, with `empty_ok`: an empty file is its (empty) bytes, as Wine's
/// d3dx_include_from_file_open (CreateFile, GetFileSize, ReadFile; dlls/d3dx9_36/shader.c)
/// reads it.
pub(super) fn read_file_ex(ctx: &mut Context, name: u32, empty_ok: bool) -> Result<Vec<u8>, u32> {
    let h = kernel32::CreateFileA(
        ctx,
        crate::Ptr::new(name),
        0x8000_0000, // GENERIC_READ
        1,           // FILE_SHARE_READ
        crate::Ptr::new(0),
        Ok(kernel32::CreationDisposition::OPEN_EXISTING),
        0,
        0,
    );
    if h.to_raw() == crate::HANDLE::invalid().to_raw() {
        return Err(surface::hresult_from_win32(kernel32::GetLastError(ctx)));
    }
    let size = kernel32::GetFileSize(ctx, h.clone(), crate::Ptr::new(0));
    let r = if size == u32::MAX || (size == 0 && !empty_ok) {
        Err(surface::hresult_from_win32(1006)) // ERROR_FILE_INVALID
    } else if size == 0 {
        Ok(Vec::new())
    } else {
        // The file and the count ReadFile writes after it; an allocation that can fail (Wine
        // maps the file, which fails on a file too big for the address space: E_OUTOFMEMORY).
        let alloc = size
            .checked_add(4)
            .and_then(|n| kernel32::lock().process_heap.try_alloc(&mut ctx.memory, n));
        let Some(buf) = alloc else {
            kernel32::CloseHandle(ctx, h);
            return Err(0x8007_000e); // E_OUTOFMEMORY
        };
        let read = buf.wrapping_add(size);
        let ok = kernel32::ReadFile(
            ctx,
            h.clone(),
            crate::Ptr::new(buf),
            size,
            crate::Ptr::new(read),
            crate::Ptr::new(0),
        );
        let got = guest::bytes(&ctx.memory, read, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes);
        let r = if !ok {
            Err(surface::hresult_from_win32(kernel32::GetLastError(ctx)))
        } else {
            Ok(guest::bytes(&ctx.memory, buf, got as usize)
                .map(<[u8]>::to_vec)
                .unwrap_or_default())
        };
        kernel32::lock().process_heap.free(&mut ctx.memory, buf);
        r
    };
    kernel32::CloseHandle(ctx, h);
    r
}

/// HRESULT D3DXCreateTextureFromFileExA(device, file, width, height, miplevels, usage,
/// format, pool, filter, mipfilter, colorkey, srcinfo, palette, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateTextureFromFileExA/ExW: D3DERR_INVALIDCALL for a NULL
/// device, name or out pointer; D3DXERR_INVALIDDATA when the file can't be read; then the
/// file in memory.
#[win32_derive::dllexport]
pub fn D3DXCreateTextureFromFileExA(
    ctx: &mut Context,
    pDevice: u32,
    pSrcFile: u32,
    Width: u32,
    Height: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppTexture: u32,
) -> u32 {
    note("D3DXCreateTextureFromFileExA");
    if pDevice == 0 || pSrcFile == 0 || ppTexture == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Ok(bytes) = read_file(ctx, pSrcFile) else {
        return D3DXERR_INVALIDDATA;
    };
    let a = FromFile {
        device: pDevice,
        size: [Width, Height, 1],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_from_bytes(ctx, TexKind::Texture, &bytes, &a, pSrcInfo, ppTexture)
}

/// HRESULT D3DXCreateCubeTextureFromFileExA(device, file, size, miplevels, usage, format,
/// pool, filter, mipfilter, colorkey, srcinfo, palette, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateCubeTextureFromFileExA: D3DERR_INVALIDCALL for a NULL
/// name; D3DXERR_INVALIDDATA when the file can't be read; then the file in memory (whose
/// NULL checks cover the device and out pointer).
#[win32_derive::dllexport]
pub fn D3DXCreateCubeTextureFromFileExA(
    ctx: &mut Context,
    pDevice: u32,
    pSrcFile: u32,
    Size: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppCubeTexture: u32,
) -> u32 {
    note("D3DXCreateCubeTextureFromFileExA");
    if pSrcFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Ok(bytes) = read_file(ctx, pSrcFile) else {
        return D3DXERR_INVALIDDATA;
    };
    if pDevice == 0 || ppCubeTexture == 0 {
        return D3DERR_INVALIDCALL;
    }
    let a = FromFile {
        device: pDevice,
        size: [Size, Size, 1],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_from_bytes(ctx, TexKind::Cube, &bytes, &a, pSrcInfo, ppCubeTexture)
}

/// HRESULT D3DXCreateVolumeTextureFromFileExA(device, file, width, height, depth, miplevels,
/// usage, format, pool, filter, mipfilter, colorkey, srcinfo, palette, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateVolumeTextureFromFileExA: as the cube one.
#[win32_derive::dllexport]
pub fn D3DXCreateVolumeTextureFromFileExA(
    ctx: &mut Context,
    pDevice: u32,
    pSrcFile: u32,
    Width: u32,
    Height: u32,
    Depth: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    Filter: u32,
    MipFilter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
    pPalette: u32,
    ppVolumeTexture: u32,
) -> u32 {
    note("D3DXCreateVolumeTextureFromFileExA");
    if pSrcFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Ok(bytes) = read_file(ctx, pSrcFile) else {
        return D3DXERR_INVALIDDATA;
    };
    if pDevice == 0 || ppVolumeTexture == 0 {
        return D3DERR_INVALIDCALL;
    }
    let a = FromFile {
        device: pDevice,
        size: [Width, Height, Depth],
        miplevels: MipLevels,
        usage: Usage,
        format: Format,
        pool: Pool,
        filter: Filter,
        mip_filter: MipFilter,
        color_key: ColorKey,
        palette: pPalette,
    };
    texture_from_bytes(ctx, TexKind::Volume, &bytes, &a, pSrcInfo, ppVolumeTexture)
}

/// HRESULT D3DXGetImageInfoFromFileInMemory(data, size, info). Wine:
/// dlls/d3dx9_36/surface.c D3DXGetImageInfoFromFileInMemory: D3DERR_INVALIDCALL for NULL data
/// or a zero size; D3D_OK without looking for a NULL info; D3DXERR_INVALIDDATA for anything
/// D3DX can't read.
#[win32_derive::dllexport]
pub fn D3DXGetImageInfoFromFileInMemory(
    ctx: &mut Context,
    pSrcData: u32,
    SrcDataSize: u32,
    pSrcInfo: u32,
) -> u32 {
    note("D3DXGetImageInfoFromFileInMemory");
    if pSrcData == 0 || SrcDataSize == 0 {
        return D3DERR_INVALIDCALL;
    }
    if pSrcInfo == 0 {
        return S_OK;
    }
    let Some(bytes) = file_bytes(ctx, pSrcData, SrcDataSize) else {
        return D3DERR_INVALIDCALL;
    };
    match image::init(&bytes, 0, true).ok().and_then(|i| i.info()) {
        Some(info) => {
            put_info(ctx, pSrcInfo, &info);
            S_OK
        }
        None => D3DXERR_INVALIDDATA,
    }
}
// provenance-end

// provenance: wine-port dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromFileInMemory (lines ~350-420) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// HRESULT D3DXLoadSurfaceFromFileInMemory(surface, palette, rect, data, size, srcrect,
/// filter, colorkey, srcinfo). Wine: dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromFileInMemory:
/// D3DERR_INVALIDCALL for a NULL surface or data, a zero size or an invalid filter; every
/// later failure is D3DXERR_INVALIDDATA; the image's first level (its `srcrect`, or all of it)
/// loaded as D3DXLoadSurfaceFromMemory does.
#[win32_derive::dllexport]
pub fn D3DXLoadSurfaceFromFileInMemory(
    ctx: &mut Context,
    pDestSurface: u32,
    pDestPalette: u32,
    pDestRect: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    pSrcRect: u32,
    Filter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
) -> u32 {
    note("D3DXLoadSurfaceFromFileInMemory");
    if pDestSurface == 0 || pSrcData == 0 || SrcDataSize == 0 {
        return D3DERR_INVALIDCALL;
    }
    let filter = match handle_load_filter(Filter) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let Some(bytes) = file_bytes(ctx, pSrcData, SrcDataSize) else {
        return D3DERR_INVALIDCALL;
    };
    let Ok(img) = image::init(&bytes, 0, false) else {
        return D3DXERR_INVALIDDATA;
    };
    let Some(info) = img.info() else {
        return D3DXERR_INVALIDDATA;
    };
    let rect = if pSrcRect != 0 {
        read_rect(ctx, pSrcRect)
    } else {
        [0, 0, info[0] as i32, info[1] as i32]
    };
    // Wine doesn't check the rect against the image (it reads past it); one outside it is
    // a failure here, which Wine's export reports as D3DXERR_INVALIDDATA too.
    if rect[0] < 0
        || rect[1] < 0
        || rect[0] > rect[2]
        || rect[1] > rect[3]
        || rect[2] as u32 > info[0]
        || rect[3] as u32 > info[1]
    {
        return D3DXERR_INVALIDDATA;
    }
    let Ok(src) = img.pixels(0, 0) else {
        return D3DXERR_INVALIDDATA;
    };
    let sd = pixel::desc(img.format);
    let scratch = Scratch::new(ctx);
    let hr = surface::load_surface_from_memory(
        ctx,
        &scratch,
        pDestSurface,
        pDestPalette,
        pDestRect,
        Source::Host(&src),
        &sd,
        rect,
        filter,
        ColorKey,
    );
    scratch.done(ctx);
    if hr != S_OK {
        return D3DXERR_INVALIDDATA;
    }
    put_info(ctx, pSrcInfo, &info);
    S_OK
}

// provenance: wine-informed dlls/d3d9/device.c d3d9_device_StretchRect checks (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's d3d9 StretchRect would take the copy: both surfaces in D3DPOOL_DEFAULT and the
/// destination a render target, depth surface or plain surface (not a texture's level)
/// (Wine: dlls/d3d9/device.c d3d9_device_StretchRect's checks).
fn stretch_rect_allowed(src: &d3d9::Object, dst: &d3d9::Object) -> bool {
    src.pool == D3DPOOL_DEFAULT
        && dst.pool == D3DPOOL_DEFAULT
        && !(dst.parent != 0 && dst.usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) == 0)
        && src.usage & D3DUSAGE_DEPTHSTENCIL == 0
}

// provenance: wine-port dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromSurface (lines ~590-720) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromSurface (after the NULL checks).
#[allow(clippy::too_many_arguments)]
fn load_surface_from_surface(
    ctx: &mut Context,
    dst: u32,
    dst_palette: u32,
    dst_rect: Option<[i32; 4]>,
    src: u32,
    src_palette: u32,
    src_rect: Option<[i32; 4]>,
    filter: u32,
    color_key: u32,
) -> u32 {
    let filter = match handle_load_filter(filter) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let scratch = Scratch::new(ctx);
    let (Some(sdesc), Some(ddesc)) = (get_desc(ctx, &scratch, src), get_desc(ctx, &scratch, dst))
    else {
        scratch.done(ctx);
        return D3DERR_INVALIDCALL;
    };
    scratch.done(ctx);
    let check = |r: [i32; 4], w: u32, h: u32| -> Result<(), u32> {
        if r[0] == r[2] || r[1] == r[3] {
            // Wine: "Empty rect specified."
            return Err(if filter == pixel::D3DX_FILTER_NONE {
                S_OK
            } else {
                E_FAIL
            });
        }
        if r[0] > r[2]
            || r[2] as u32 > w
            || r[0] < 0
            || r[0] as u32 > w
            || r[1] > r[3]
            || r[3] as u32 > h
            || r[1] < 0
            || r[1] as u32 > h
        {
            return Err(D3DERR_INVALIDCALL);
        }
        Ok(())
    };
    let sr = match src_rect {
        Some(r) => {
            if let Err(hr) = check(r, sdesc.width, sdesc.height) {
                return hr;
            }
            r
        }
        None => [0, 0, sdesc.width as i32, sdesc.height as i32],
    };
    let dr = match dst_rect {
        Some(r) => {
            if let Err(hr) = check(r, ddesc.width, ddesc.height) {
                return hr;
            }
            r
        }
        None => [0, 0, ddesc.width as i32, ddesc.height as i32],
    };
    let (sw, sh) = (sr[2].wrapping_sub(sr[0]), sr[3].wrapping_sub(sr[1]));
    let (dw, dh) = (dr[2].wrapping_sub(dr[0]), dr[3].wrapping_sub(dr[1]));
    if dst_palette == 0 && src_palette == 0 && color_key == 0 {
        let sd = pixel::from_d3dformat(sdesc.format).map(pixel::desc);
        let dd = pixel::from_d3dformat(ddesc.format).map(pixel::desc);
        let aligned = |r: [i32; 4], d: Option<Desc>| {
            d.is_none_or(|d| {
                r[0] & (d.bw as i32).wrapping_sub(1) == 0
                    && r[1] & (d.bh as i32).wrapping_sub(1) == 0
            })
        };
        let d3d_filter = if sdesc.format == ddesc.format
            && sw == dw
            && sh == dh
            && aligned(sr, sd)
            && aligned(dr, dd)
        {
            Some(0) // D3DTEXF_NONE
        } else {
            match filter {
                pixel::D3DX_FILTER_NONE => Some(0),
                pixel::D3DX_FILTER_POINT => Some(1),
                pixel::D3DX_FILTER_LINEAR => Some(2),
                _ => None,
            }
        };
        let so = object(src);
        let dobj = object(dst);
        if let (Some(f), Some(so), Some(dobj)) = (d3d_filter, so, dobj)
            && stretch_rect_allowed(&so, &dobj)
        {
            let s = Scratch::new(ctx);
            ctx.memory.write(s.addr(), sr);
            ctx.memory.write(s.addr().wrapping_add(16), dr);
            let device = d3d9::lock().device;
            let hr = IDirect3DDevice9::StretchRect(
                ctx,
                device,
                src,
                s.addr(),
                dst,
                s.addr().wrapping_add(16),
                f,
            );
            s.done(ctx);
            if hr == S_OK {
                return S_OK;
            }
        }
    }
    let scratch = Scratch::new(ctx);
    let Ok((bits, pitch)) = surface::lock_rect(ctx, &scratch, src, None, D3DLOCK_READONLY) else {
        scratch.done(ctx);
        return D3DXERR_INVALIDDATA;
    };
    ctx.memory.write(scratch.addr().wrapping_add(32), sr);
    ctx.memory.write(scratch.addr().wrapping_add(48), dr);
    let hr = surface::D3DXLoadSurfaceFromMemory(
        ctx,
        dst,
        dst_palette,
        scratch.addr().wrapping_add(48),
        bits,
        sdesc.format,
        pitch,
        src_palette,
        scratch.addr().wrapping_add(32),
        filter,
        color_key,
    );
    scratch.done(ctx);
    if d3d9::IDirect3DSurface9::UnlockRect(ctx, src) != S_OK {
        return D3DXERR_INVALIDDATA;
    }
    hr
}

/// HRESULT D3DXLoadSurfaceFromSurface(dst, dstpalette, dstrect, src, srcpalette, srcrect,
/// filter, colorkey). Wine: dlls/d3dx9_36/surface.c D3DXLoadSurfaceFromSurface:
/// D3DERR_INVALIDCALL for a NULL surface, an invalid filter or a rect outside its surface; an
/// empty rect is D3D_OK with D3DX_FILTER_NONE, else E_FAIL; StretchRect where d3d9 can do it,
/// else the source locked and loaded as D3DXLoadSurfaceFromMemory does (D3DXERR_INVALIDDATA
/// when it can't be locked).
#[win32_derive::dllexport]
pub fn D3DXLoadSurfaceFromSurface(
    ctx: &mut Context,
    pDestSurface: u32,
    pDestPalette: u32,
    pDestRect: u32,
    pSrcSurface: u32,
    pSrcPalette: u32,
    pSrcRect: u32,
    Filter: u32,
    ColorKey: u32,
) -> u32 {
    note("D3DXLoadSurfaceFromSurface");
    if pDestSurface == 0 || pSrcSurface == 0 {
        return D3DERR_INVALIDCALL;
    }
    let dr = (pDestRect != 0).then(|| read_rect(ctx, pDestRect));
    let sr = (pSrcRect != 0).then(|| read_rect(ctx, pSrcRect));
    load_surface_from_surface(
        ctx,
        pDestSurface,
        pDestPalette,
        dr,
        pSrcSurface,
        pSrcPalette,
        sr,
        Filter,
        ColorKey,
    )
}

// ---- volumes ----

// provenance-begin: wine-port dlls/d3dx9_36/volume.c d3dx_load_volume_from_memory, D3DXLoadVolumeFromFileInMemory, D3DXLoadVolumeFromVolume (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/volume.c d3dx_load_volume_from_memory: `src` holds the source box's
/// pixels (from its first byte).
fn load_volume_from_px(
    ctx: &mut Context,
    volume: u32,
    dst_palette: u32,
    dst_box: Option<[u32; 6]>,
    src: &Px,
    sd: &Desc,
    filter: u32,
    color_key: u32,
) -> u32 {
    let Some(desc) = volume_desc(ctx, volume) else {
        return D3DERR_INVALIDCALL;
    };
    let [format, _, _, _, w, h, d] = desc;
    let Some(dd) = pixel::from_d3dformat(format).map(pixel::desc) else {
        return E_NOTIMPL;
    };
    let bx = match dst_box {
        None => [0, 0, w, h, 0, d],
        Some(b) => {
            if b[0] >= b[2] || b[2] > w || b[1] >= b[3] || b[3] > h || b[4] >= b[5] || b[5] > d {
                return D3DERR_INVALIDCALL;
            }
            b
        }
    };
    let rect = [bx[0] as i32, bx[1] as i32, bx[2] as i32, bx[3] as i32];
    let a = surface::aligned_rect(rect, w, h, &dd);
    let aligned = [
        a[0] as u32,
        a[1] as u32,
        a[2] as u32,
        a[3] as u32,
        bx[4],
        bx[5],
    ];
    let [row, slice, bits] = match lock_box(ctx, volume, Some(aligned)) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let size = [
        aligned[2].wrapping_sub(aligned[0]),
        aligned[3].wrapping_sub(aligned[1]),
        aligned[5].wrapping_sub(aligned[4]),
    ];
    let mut dst = Px {
        buf: Vec::new(),
        off: 0,
        row_pitch: row,
        slice_pitch: slice,
        palette: read_palette(ctx, dst_palette),
        size,
        rect: [
            rect[0].wrapping_sub(a[0]),
            rect[1].wrapping_sub(a[1]),
            rect[2].wrapping_sub(a[0]),
            rect[3].wrapping_sub(a[1]),
        ],
    };
    let hr = if fill_from_guest(ctx, &mut dst, &dd, bits).is_none() {
        D3DERR_INVALIDCALL
    } else {
        match pixel::load(&mut dst, &dd, src, sd, filter, color_key) {
            Ok(()) => {
                guest::write_bytes(&mut ctx.memory, bits, &dst.buf);
                S_OK
            }
            Err(hr) => hr,
        }
    };
    d3d9::IDirect3DVolume9::UnlockBox(ctx, volume);
    hr
}

/// The pixels of `bx` of a level whose pixels are `px` (Wine's d3dx_pixels_init with a box),
/// taking its buffer rather than copying it.
fn boxed(px: Px, sd: &Desc, bx: [u32; 6]) -> Px {
    let (off, mut sub) =
        pixel::pixels_init(sd, px.row_pitch, px.slice_pitch, px.palette.clone(), bx);
    sub.buf = px.buf;
    sub.off = off as usize;
    sub
}

/// Wine: dlls/d3dx9_36/volume.c D3DXLoadVolumeFromFileInMemory (after the NULL checks).
fn load_volume_from_file(
    ctx: &mut Context,
    volume: u32,
    dst_palette: u32,
    dst_box: u32,
    bytes: &[u8],
    src_box: u32,
    filter: u32,
    color_key: u32,
    info_out: u32,
) -> u32 {
    let filter = match handle_load_filter(filter) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let Ok(img) = image::init(bytes, 0, false) else {
        return D3DXERR_INVALIDDATA;
    };
    let Some(info) = img.info() else {
        return D3DXERR_INVALIDDATA;
    };
    let bx = if src_box != 0 {
        let b: [u32; 6] = ctx.memory.read(src_box);
        if b[2] > info[0] || b[3] > info[1] || b[5] > info[2] {
            return D3DERR_INVALIDCALL;
        }
        if b[0] >= b[2] || b[1] >= b[3] || b[4] >= b[5] {
            return E_FAIL;
        }
        b
    } else {
        [0, 0, info[0], info[1], 0, info[2]]
    };
    let Ok(level) = img.pixels(0, 0) else {
        return E_FAIL;
    };
    let sd = pixel::desc(img.format);
    let src = boxed(level, &sd, bx);
    let db = (dst_box != 0).then(|| ctx.memory.read::<[u32; 6]>(dst_box));
    let hr = load_volume_from_px(ctx, volume, dst_palette, db, &src, &sd, filter, color_key);
    if hr == S_OK {
        put_info(ctx, info_out, &info);
    }
    hr
}

/// HRESULT D3DXLoadVolumeFromFileInMemory(volume, palette, box, data, size, srcbox, filter,
/// colorkey, srcinfo). Wine: dlls/d3dx9_36/volume.c D3DXLoadVolumeFromFileInMemory:
/// D3DERR_INVALIDCALL for a NULL volume or data, a zero size, an invalid filter, a source box
/// past the image or a bad destination box; D3DXERR_INVALIDDATA for a file D3DX can't read;
/// E_FAIL for an empty source box.
#[win32_derive::dllexport]
pub fn D3DXLoadVolumeFromFileInMemory(
    ctx: &mut Context,
    pDestVolume: u32,
    pDestPalette: u32,
    pDestBox: u32,
    pSrcData: u32,
    SrcDataSize: u32,
    pSrcBox: u32,
    Filter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
) -> u32 {
    note("D3DXLoadVolumeFromFileInMemory");
    if pDestVolume == 0 || pSrcData == 0 || SrcDataSize == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(bytes) = file_bytes(ctx, pSrcData, SrcDataSize) else {
        return D3DERR_INVALIDCALL;
    };
    load_volume_from_file(
        ctx,
        pDestVolume,
        pDestPalette,
        pDestBox,
        &bytes,
        pSrcBox,
        Filter,
        ColorKey,
        pSrcInfo,
    )
}

/// HRESULT D3DXLoadVolumeFromFileA(volume, palette, box, file, srcbox, filter, colorkey,
/// srcinfo). Wine: dlls/d3dx9_36/volume.c D3DXLoadVolumeFromFileA/W: D3DERR_INVALIDCALL for a
/// NULL volume or name; D3DXERR_INVALIDDATA when the file can't be read; then the file in
/// memory.
#[win32_derive::dllexport]
pub fn D3DXLoadVolumeFromFileA(
    ctx: &mut Context,
    pDestVolume: u32,
    pDestPalette: u32,
    pDestBox: u32,
    pSrcFile: u32,
    pSrcBox: u32,
    Filter: u32,
    ColorKey: u32,
    pSrcInfo: u32,
) -> u32 {
    note("D3DXLoadVolumeFromFileA");
    if pDestVolume == 0 || pSrcFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Ok(bytes) = read_file(ctx, pSrcFile) else {
        return D3DXERR_INVALIDDATA;
    };
    load_volume_from_file(
        ctx,
        pDestVolume,
        pDestPalette,
        pDestBox,
        &bytes,
        pSrcBox,
        Filter,
        ColorKey,
        pSrcInfo,
    )
}

/// Wine: dlls/d3dx9_36/volume.c D3DXLoadVolumeFromVolume (the whole source) and
/// D3DXLoadVolumeFromMemory's checks, for D3DXFilterTexture.
fn load_volume_from_volume(
    ctx: &mut Context,
    dst: u32,
    palette: u32,
    src: u32,
    filter: u32,
) -> u32 {
    let filter = match handle_load_filter(filter) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let Some([format, _, _, _, w, h, d]) = volume_desc(ctx, src) else {
        return D3DERR_INVALIDCALL;
    };
    let [row, slice, bits] = match lock_box(ctx, src, None) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let hr = match pixel::from_d3dformat(format).map(pixel::desc) {
        None => E_NOTIMPL,
        Some(sd) => {
            let pal = read_palette(ctx, palette);
            match locked_px(ctx, &sd, bits, row, slice, [w, h, d], pal) {
                Some(px) => load_volume_from_px(ctx, dst, palette, None, &px, &sd, filter, 0),
                None => D3DERR_INVALIDCALL,
            }
        }
    };
    d3d9::IDirect3DVolume9::UnlockBox(ctx, src);
    hr
}
// provenance-end

// ---- D3DXFilterTexture, D3DXFillTexture ----

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXFilterTexture (lines 42-163) (LGPL-2.1-or-later)
/// Wine: dlls/d3dx9_36/texture.c D3DXFilterTexture.
fn filter_texture(
    ctx: &mut Context,
    texture: u32,
    palette: u32,
    srclevel: u32,
    filter: u32,
) -> u32 {
    if texture == 0 {
        return D3DERR_INVALIDCALL;
    }
    if filter != D3DX_DEFAULT && !pixel::validate_filter(filter) {
        return D3DERR_INVALIDCALL;
    }
    let Some(o) = object(texture) else {
        return D3DERR_INVALIDCALL;
    };
    let (count, faces) = levels(&o);
    let srclevel = if srclevel == D3DX_DEFAULT {
        0
    } else if srclevel >= count {
        return D3DERR_INVALIDCALL;
    } else {
        srclevel
    };
    let level_size = |l: u32| {
        sub(&o, 0, l)
            .and_then(|s| object(s))
            .map_or([1, 1, 1], |s| [s.width, s.height, s.depth.max(1)])
    };
    let default_filter = |pow2: bool| {
        if pow2 {
            D3DX_FILTER_BOX
        } else {
            D3DX_FILTER_BOX | D3DX_FILTER_DITHER
        }
    };
    match o.kind {
        Some(Kind::Texture) | Some(Kind::CubeTexture) => {
            let [w, h, _] = level_size(srclevel);
            let filter = if filter == D3DX_DEFAULT {
                default_filter(is_pow2(w) && is_pow2(h))
            } else {
                filter
            };
            for face in 0..faces {
                let Some(mut top) = sub(&o, face, srclevel) else {
                    return D3DERR_INVALIDCALL;
                };
                let mut level = srclevel.wrapping_add(1);
                while let Some(mip) = sub(&o, face, level) {
                    let hr = load_surface_from_surface(
                        ctx, mip, palette, None, top, palette, None, filter, 0,
                    );
                    top = mip;
                    if hr != S_OK {
                        return hr;
                    }
                    level = level.wrapping_add(1);
                }
            }
            S_OK
        }
        Some(Kind::VolumeTexture) => {
            let [w, h, d] = level_size(srclevel);
            let filter = if filter == D3DX_DEFAULT {
                default_filter(is_pow2(w) && is_pow2(h) && is_pow2(d))
            } else {
                filter
            };
            let Some(mut top) = sub(&o, 0, srclevel) else {
                return D3DERR_INVALIDCALL;
            };
            for level in srclevel.wrapping_add(1)..count {
                let Some(mip) = sub(&o, 0, level) else {
                    break;
                };
                let hr = load_volume_from_volume(ctx, mip, palette, top, filter);
                top = mip;
                if hr != S_OK {
                    return hr;
                }
            }
            S_OK
        }
        _ => D3DERR_INVALIDCALL,
    }
}

/// HRESULT D3DXFilterTexture(texture, palette, srclevel, filter). Wine:
/// dlls/d3dx9_36/texture.c D3DXFilterTexture: D3DERR_INVALIDCALL for a NULL texture, an
/// invalid filter or a source level past the texture's; each level after `srclevel` loaded
/// from the one before (D3DX_DEFAULT: BOX, with DITHER for a size not a power of two).
#[win32_derive::dllexport]
pub fn D3DXFilterTexture(
    ctx: &mut Context,
    pBaseTexture: u32,
    pPalette: u32,
    SrcLevel: u32,
    Filter: u32,
) -> u32 {
    note("D3DXFilterTexture");
    filter_texture(ctx, pBaseTexture, pPalette, SrcLevel, Filter)
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXFillTexture (lines 1271-1335) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/texture.c D3DXFillTexture over `function(coord, texel_size)` giving
/// (r, g, b, a): every level's texels from their centres.
pub(super) fn fill_texture(
    ctx: &mut Context,
    texture: u32,
    mut function: impl FnMut(&mut Context, [f32; 2], [f32; 2]) -> [f32; 4],
) -> u32 {
    let Some(o) = object(texture) else {
        return D3DERR_INVALIDCALL;
    };
    let (count, _) = levels(&o);
    for m in 0..count {
        let Some(level) = sub(&o, 0, m) else {
            return D3DERR_INVALIDCALL;
        };
        let Some(lo) = object(level) else {
            return D3DERR_INVALIDCALL;
        };
        let Some(d) = pixel::from_d3dformat(lo.format).map(pixel::desc) else {
            return D3DERR_INVALIDCALL;
        };
        if d.index() || d.compressed() {
            // Wine: "Unsupported texture format".
            return D3DERR_INVALIDCALL;
        }
        let s = Scratch::new(ctx);
        let r = surface::lock_rect(ctx, &s, level, None, 0);
        s.done(ctx);
        let (bits, pitch) = match r {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let (w, h) = (lo.width, lo.height);
        let size = [1.0f32 / w as f32, 1.0f32 / h as f32];
        for y in 0..h {
            let cy = (y as f32 + 0.5f32) / h as f32;
            for x in 0..w {
                let cx = (x as f32 + 0.5f32) / w as f32;
                let v = function(ctx, [cx, cy], size);
                let px = pixel::encode_full(&d, v);
                let at = bits
                    .wrapping_add(y.wrapping_mul(pitch))
                    .wrapping_add(x.wrapping_mul(d.bpp));
                guest::write_bytes(
                    &mut ctx.memory,
                    at,
                    px.get(..d.bpp as usize).unwrap_or_default(),
                );
            }
        }
        let hr = d3d9::IDirect3DSurface9::UnlockRect(ctx, level);
        if hr != S_OK {
            return hr;
        }
    }
    S_OK
}

/// HRESULT D3DXFillTexture(texture, function, data). Wine: dlls/d3dx9_36/texture.c
/// D3DXFillTexture: D3DERR_INVALIDCALL for a NULL texture or function, or a level of an index,
/// compressed or unknown format; `function(out, texcoord, texelsize, data)` (LPD3DXFILL2D,
/// stdcall) for every texel of every level, its D3DXVECTOR4 written in the level's format.
#[win32_derive::dllexport]
pub fn D3DXFillTexture(ctx: &mut Context, pTexture: u32, pFunction: u32, pData: u32) -> u32 {
    note("D3DXFillTexture");
    if pTexture == 0 || pFunction == 0 {
        return D3DERR_INVALIDCALL;
    }
    // out (16 bytes), texcoord (8), texelsize (8).
    let s = Scratch::new(ctx);
    let (out, coord, size) = (
        s.addr(),
        s.addr().wrapping_add(16),
        s.addr().wrapping_add(24),
    );
    let f = ctx.indirect32(pFunction);
    let hr = fill_texture(ctx, pTexture, |ctx, c, sz| {
        ctx.memory.write(coord, c.map(f32::to_bits));
        ctx.memory.write(size, sz.map(f32::to_bits));
        ctx.memory.write(out, [0u32; 4]);
        ctx.call_guest(f, &[out, coord, size, pData]);
        ctx.memory.read::<[u32; 4]>(out).map(f32::from_bits)
    });
    s.done(ctx);
    hr
}

// ---- saving ----

// provenance-begin: wine-informed dlls/d3dx9_36/volume.c D3DXSaveVolumeToFileInMemory (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/volume.c D3DXSaveVolumeToFileInMemory, the file's bytes.
fn save_volume(
    ctx: &mut Context,
    format: u32,
    volume: u32,
    palette: u32,
    bx: u32,
) -> Result<Vec<u8>, u32> {
    if volume == 0 || format > D3DXIFF_PFM {
        return Err(D3DERR_INVALIDCALL);
    }
    // Wine has no writer for these either (E_NOTIMPL, as Wine: not a faked site).
    if matches!(format, D3DXIFF_HDR | D3DXIFF_PFM | D3DXIFF_PPM) {
        return Err(E_NOTIMPL);
    }
    let [vf, _, _, _, w, h, d] = volume_desc(ctx, volume).ok_or(D3DERR_INVALIDCALL)?;
    let sd = pixel::from_d3dformat(vf)
        .map(pixel::desc)
        .ok_or(E_NOTIMPL)?;
    let pal = read_palette(ctx, palette);
    if pal.is_none() && sd.index() {
        return Err(E_NOTIMPL);
    }
    let b = if bx != 0 {
        let b: [u32; 6] = ctx.memory.read(bx);
        if b[0] >= b[2] || b[2] > w || b[1] >= b[3] || b[3] > h || b[4] >= b[5] || b[5] > d {
            return Err(D3DERR_INVALIDCALL);
        }
        b
    } else {
        [0, 0, w, h, 0, d]
    };
    let [row, slice, bits] = lock_box(ctx, volume, None)?;
    let (off, mut px) = pixel::pixels_init(&sd, row, slice, pal, b);
    let r = match fill_from_guest(ctx, &mut px, &sd, bits.wrapping_add(off)) {
        Some(()) => save_pixels(&px, &sd, format),
        None => Err(D3DERR_INVALIDCALL),
    };
    d3d9::IDirect3DVolume9::UnlockBox(ctx, volume);
    r
}

/// HRESULT D3DXSaveVolumeToFileA(file, format, volume, palette, box). Wine:
/// dlls/d3dx9_36/volume.c D3DXSaveVolumeToFileA: D3DERR_INVALIDCALL for a NULL name, a NULL
/// volume, a format past D3DXIFF_PFM or a bad box; E_NOTIMPL for PPM/HDR/PFM, an unknown
/// format or an index format without a palette; the volume saved as surfaces are (DDS
/// keeps its depth) and written to the file.
#[win32_derive::dllexport]
pub fn D3DXSaveVolumeToFileA(
    ctx: &mut Context,
    pDestFile: u32,
    DestFormat: u32,
    pSrcVolume: u32,
    pSrcPalette: u32,
    pSrcBox: u32,
) -> u32 {
    note("D3DXSaveVolumeToFileA");
    if pDestFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    match save_volume(ctx, DestFormat, pSrcVolume, pSrcPalette, pSrcBox) {
        Ok(bytes) => write_file(ctx, pDestFile, &bytes),
        Err(hr) => hr,
    }
}
// provenance-end

/// HRESULT D3DXSaveSurfaceToFileInMemory(buffer, format, surface, palette, rect). Wine:
/// dlls/d3dx9_36/surface.c D3DXSaveSurfaceToFileInMemory: D3DXSaveSurfaceToFileA's file in a
/// new ID3DXBuffer; D3DERR_INVALIDCALL for a NULL buffer pointer too.
#[win32_derive::dllexport]
pub fn D3DXSaveSurfaceToFileInMemory(
    ctx: &mut Context,
    ppDestBuf: u32,
    DestFormat: u32,
    pSrcSurface: u32,
    pSrcPalette: u32,
    pSrcRect: u32,
) -> u32 {
    note("D3DXSaveSurfaceToFileInMemory");
    if ppDestBuf == 0 {
        return D3DERR_INVALIDCALL;
    }
    match surface::save_surface(ctx, DestFormat, pSrcSurface, pSrcPalette, pSrcRect) {
        Ok(bytes) => match super::new_buffer(ctx, &bytes) {
            Ok(buf) => {
                ctx.memory.write::<u32>(ppDestBuf, buf);
                S_OK
            }
            Err(hr) => hr,
        },
        Err(hr) => hr,
    }
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXSaveTextureToFileInMemory (lines 1865-~1990) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/d3dx9_36/texture.c D3DXSaveTextureToFileInMemory, the file's bytes: a DDS of
/// every level (and face); other formats save the first level (positive X face) as
/// D3DXSaveSurfaceToFileInMemory or D3DXSaveVolumeToFileInMemory does.
pub(super) fn save_texture(
    ctx: &mut Context,
    format: u32,
    texture: u32,
    palette: u32,
) -> Result<Vec<u8>, u32> {
    if texture == 0 || format > D3DXIFF_PFM {
        return Err(D3DERR_INVALIDCALL);
    }
    let o = object(texture).ok_or(D3DERR_INVALIDCALL)?;
    let (count, faces) = levels(&o);
    let kind = match o.kind {
        Some(k @ (Kind::Texture | Kind::CubeTexture | Kind::VolumeTexture)) => k,
        _ => return Err(D3DERR_INVALIDCALL),
    };
    if format != D3DXIFF_DDS {
        let first = sub(&o, 0, 0).ok_or(D3DERR_INVALIDCALL)?;
        return if kind == Kind::VolumeTexture {
            save_volume(ctx, format, first, palette, 0)
        } else {
            surface::save_surface(ctx, format, first, palette, 0)
        };
    }
    let first = sub(&o, 0, 0).and_then(object).ok_or(D3DERR_INVALIDCALL)?;
    let sd = pixel::from_d3dformat(first.format)
        .map(pixel::desc)
        .ok_or(E_NOTIMPL)?;
    let pal = read_palette(ctx, palette);
    if sd.index() && pal.is_none() {
        return Err(E_NOTIMPL);
    }
    surface::dds_pixel_format(sd.id).ok_or(E_NOTIMPL)?;
    let size = [first.width, first.height, first.depth.max(1)];
    let mut out = surface::dds_header_ex(sd.id, size, count, kind == Kind::CubeTexture);
    if let Some(p) = &pal
        && sd.index()
    {
        for i in 0..256usize {
            out.extend(p.get(i).copied().unwrap_or_default());
        }
    }
    for face in 0..faces {
        for level in 0..count {
            let s = sub(&o, face, level).ok_or(D3DERR_INVALIDCALL)?;
            let lo = object(s).ok_or(D3DERR_INVALIDCALL)?;
            let lsize = [lo.width, lo.height, lo.depth.max(1)];
            let (bits, row, slice) = if kind == Kind::VolumeTexture {
                let [row, slice, bits] = lock_box(ctx, s, None)?;
                (bits, row, slice)
            } else {
                let sc = Scratch::new(ctx);
                let r = surface::lock_rect(ctx, &sc, s, None, D3DLOCK_READONLY);
                sc.done(ctx);
                let (bits, pitch) = r?;
                (bits, pitch, 0)
            };
            let px = locked_px(ctx, &sd, bits, row, slice, lsize, pal.clone());
            if kind == Kind::VolumeTexture {
                d3d9::IDirect3DVolume9::UnlockBox(ctx, s);
            } else {
                d3d9::IDirect3DSurface9::UnlockRect(ctx, s);
            }
            let px = px.ok_or(D3DERR_INVALIDCALL)?;
            // d3dx_load_pixels_from_pixels with the same format, no filter: the level's
            // bytes at the DDS file's pitch.
            let (pitch, lslice) = sd.pitch_size(lsize[0], lsize[1]);
            let mut dst = Px {
                buf: vec![0u8; (lslice as usize).saturating_mul(lsize[2] as usize)],
                off: 0,
                row_pitch: pitch,
                slice_pitch: lslice,
                palette: pal.clone(),
                size: lsize,
                rect: [0, 0, lsize[0] as i32, lsize[1] as i32],
            };
            pixel::load(&mut dst, &sd, &px, &sd, pixel::D3DX_FILTER_NONE, 0)?;
            out.extend_from_slice(&dst.buf);
        }
    }
    Ok(out)
}

/// HRESULT D3DXSaveTextureToFileA(file, format, texture, palette). Wine:
/// dlls/d3dx9_36/texture.c D3DXSaveTextureToFileA: D3DERR_INVALIDCALL for a NULL name, a NULL
/// texture or a format past D3DXIFF_PFM; DDS keeps every level and face, other formats the
/// first level; written to the file.
#[win32_derive::dllexport]
pub fn D3DXSaveTextureToFileA(
    ctx: &mut Context,
    pDestFile: u32,
    DestFormat: u32,
    pSrcTexture: u32,
    pSrcPalette: u32,
) -> u32 {
    note("D3DXSaveTextureToFileA");
    if pDestFile == 0 {
        return D3DERR_INVALIDCALL;
    }
    match save_texture(ctx, DestFormat, pSrcTexture, pSrcPalette) {
        Ok(bytes) => write_file(ctx, pDestFile, &bytes),
        Err(hr) => hr,
    }
}

/// HRESULT D3DXCreateBuffer(size, buffer). Wine: dlls/d3dx9_36/core.c D3DXCreateBuffer:
/// D3DERR_INVALIDCALL for a NULL out pointer; else a zeroed ID3DXBuffer of `size` bytes.
#[win32_derive::dllexport]
pub fn D3DXCreateBuffer(ctx: &mut Context, NumBytes: u32, ppBuffer: u32) -> u32 {
    note("D3DXCreateBuffer");
    if ppBuffer == 0 {
        return D3DERR_INVALIDCALL;
    }
    // Zeroed in guest memory directly (Wine's calloc of `size`), with an allocation that can
    // fail: a guest-chosen size the heap can't hold is E_OUTOFMEMORY, as in Wine, not a host
    // vector of that size and a panic.
    let Some(mem) = kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, NumBytes.max(4))
    else {
        return 0x8007_000e; // E_OUTOFMEMORY
    };
    if let Some(b) = guest::bytes_mut(&mut ctx.memory, mem, NumBytes as usize) {
        b.fill(0);
    }
    let buf = super::ID3DXBuffer::new(ctx);
    super::lock().buffers.insert(buf, (1, mem, NumBytes));
    if !guest::write_bytes(&mut ctx.memory, ppBuffer, &buf.to_le_bytes()) {
        // Wine's store through the pointer would fault: the buffer is released, not leaked.
        guest::bad_pointer("D3DXCreateBuffer", ppBuffer);
        super::ID3DXBuffer::Release(ctx, buf);
        return D3DERR_INVALIDCALL;
    }
    S_OK
}

/// HRESULT D3DXCreateCubeTexture(device, size, miplevels, usage, format, pool, texture). Wine:
/// dlls/d3dx9_36/texture.c D3DXCreateCubeTexture: D3DERR_INVALIDCALL for a NULL device or out
/// pointer; the size, levels and format fixed up by D3DXCheckCubeTextureRequirements
/// (check_cube_requirements); then the device's CreateCubeTexture.
#[win32_derive::dllexport]
pub fn D3DXCreateCubeTexture(
    ctx: &mut Context,
    pDevice: u32,
    Size: u32,
    MipLevels: u32,
    Usage: u32,
    Format: u32,
    Pool: u32,
    ppCubeTexture: u32,
) -> u32 {
    note("D3DXCreateCubeTexture");
    if pDevice == 0 || ppCubeTexture == 0 {
        return D3DERR_INVALIDCALL;
    }
    match create_cube_texture(ctx, pDevice, Size, MipLevels, Usage, Format, Pool) {
        Ok(t) => {
            ctx.memory.write::<u32>(ppCubeTexture, t);
            S_OK
        }
        Err(hr) => hr,
    }
}

// provenance: wine-port dlls/d3dx9_36/texture.c D3DXFillVolumeTexture (lines 1740-1807) (LGPL-2.1-or-later) (borderline: fill_texture's twin, see plans/PROVENANCE_INVENTORY.md)
/// Every level of volume texture `texture` filled from `function(coord, texel_size)` giving
/// (r, g, b, a) for each texel's centre (Wine: dlls/d3dx9_36/texture.c D3DXFillVolumeTexture's
/// behaviour: D3DERR_INVALIDCALL for an index, compressed or unknown format, or a level that
/// won't lock). A D3DPOOL_DEFAULT level without D3DUSAGE_DYNAMIC is one that won't lock: Wine's
/// LockBox fails there and tests/texture.c test_D3DXFillVolumeTexture (lines 1869-1873) expects
/// D3DERR_INVALIDCALL; the pool is checked here, from the level's GetDesc as Wine's
/// D3DXFillVolumeTexture reads GetLevelDesc, since d3d9's LockBox doesn't refuse it.
pub(super) fn fill_volume_texture(
    ctx: &mut Context,
    texture: u32,
    mut function: impl FnMut(&mut Context, [f32; 3], [f32; 3]) -> [f32; 4],
) -> u32 {
    let Some(o) = object(texture) else {
        return D3DERR_INVALIDCALL;
    };
    if o.kind != Some(Kind::VolumeTexture) {
        return D3DERR_INVALIDCALL;
    }
    let (count, _) = levels(&o);
    for m in 0..count {
        let Some(volume) = sub(&o, 0, m) else {
            return D3DERR_INVALIDCALL;
        };
        let Some([format, _, usage, pool, w, h, depth]) = volume_desc(ctx, volume) else {
            return D3DERR_INVALIDCALL;
        };
        if pool == D3DPOOL_DEFAULT && usage & D3DUSAGE_DYNAMIC == 0 {
            return D3DERR_INVALIDCALL;
        }
        let Some(d) = pixel::from_d3dformat(format).map(pixel::desc) else {
            return D3DERR_INVALIDCALL;
        };
        if d.index() || d.compressed() {
            return D3DERR_INVALIDCALL;
        }
        let Ok([row, slice, bits]) = lock_box(ctx, volume, None) else {
            return D3DERR_INVALIDCALL;
        };
        let size = [1.0f32 / w as f32, 1.0f32 / h as f32, 1.0f32 / depth as f32];
        for z in 0..depth {
            let cz = (z as f32 + 0.5f32) / depth as f32;
            for y in 0..h {
                let cy = (y as f32 + 0.5f32) / h as f32;
                for x in 0..w {
                    let cx = (x as f32 + 0.5f32) / w as f32;
                    let v = function(ctx, [cx, cy, cz], size);
                    let px = pixel::encode_full(&d, v);
                    let at = bits
                        .wrapping_add(z.wrapping_mul(slice))
                        .wrapping_add(y.wrapping_mul(row))
                        .wrapping_add(x.wrapping_mul(d.bpp));
                    guest::write_bytes(
                        &mut ctx.memory,
                        at,
                        px.get(..d.bpp as usize).unwrap_or_default(),
                    );
                }
            }
        }
        d3d9::IDirect3DVolume9::UnlockBox(ctx, volume);
    }
    S_OK
}

/// HRESULT D3DXFillVolumeTexture(texture, function, data). Wine: dlls/d3dx9_36/texture.c
/// D3DXFillVolumeTexture: D3DERR_INVALIDCALL for a NULL texture or function, or a level of an
/// index, compressed or unknown format; `function(out, texcoord, texelsize, data)`
/// (LPD3DXFILL3D, stdcall) for every texel of every level, its D3DXVECTOR4 written in the
/// level's format.
#[win32_derive::dllexport]
pub fn D3DXFillVolumeTexture(ctx: &mut Context, pTexture: u32, pFunction: u32, pData: u32) -> u32 {
    note("D3DXFillVolumeTexture");
    if pTexture == 0 || pFunction == 0 {
        return D3DERR_INVALIDCALL;
    }
    // out (16 bytes), texcoord (12), texelsize (12).
    let s = Scratch::new(ctx);
    let (out, coord, size) = (
        s.addr(),
        s.addr().wrapping_add(16),
        s.addr().wrapping_add(28),
    );
    let f = ctx.indirect32(pFunction);
    let hr = fill_volume_texture(ctx, pTexture, |ctx, c, sz| {
        ctx.memory.write(coord, c.map(f32::to_bits));
        ctx.memory.write(size, sz.map(f32::to_bits));
        ctx.memory.write(out, [0u32; 4]);
        ctx.call_guest(f, &[out, coord, size, pData]);
        ctx.memory.read::<[u32; 4]>(out).map(f32::from_bits)
    });
    s.done(ctx);
    hr
}
