// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/ddraw.c enum_devices_d3d3, ddraw_find_device, ddraw_d3dcaps1_from_7; dlls/ddraw/device.c EnumTextureFormats' format list (wine-data) (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/ddraw.c:
//   Copyright 1997-2000 Marcus Meissner
//   Copyright 1998-2000 Lionel Ulmer
//   Copyright 2000-2001 TransGaming Technologies Inc.
//   Copyright 2006 Stefan Dösinger
//   Copyright 2008 Denver Gingerich
//   Copyright 2007-2008, 2011, 2013 Stefan Dösinger for CodeWeavers
// dlls/ddraw/device.c:
//   Copyright (c) 1998-2004 Lionel Ulmer
//   Copyright (c) 2002-2005 Christian Costa
//   Copyright (c) 2006-2009, 2011-2013 Stefan Dösinger
//   Copyright (c) 2008 Alexander Dorofeyev
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! The device description (D3DDEVICEDESC) of Direct3D 1-3 devices, from the Direct3D 9 device's
//! caps as Wine's from wined3d's: dlls/ddraw/ddraw.c ddraw_get_d3dcaps (D3DDEVICEDESC7 from
//! wined3d_caps, every flag a Direct3D 7 device can't have removed) and ddraw_d3dcaps1_from_7.

use super::*;

/// D3DDEVICEDESC (v3) as 63 dwords; v1 ends at byte 172, v2 at 204 (Wine: D3DDEVICEDESC_V1/V2).
pub type Desc = [u32; 63];

pub const DESC_V1: u32 = 172;
pub const DESC_V2: u32 = 204;
pub const DESC_V3: u32 = 252;

// provenance: wine-port dlls/ddraw/ddraw.c check_d3ddevicedesc_size (LGPL-2.1-or-later)
/// Wine: check_d3ddevicedesc_size.
pub fn desc_size_ok(size: u32) -> bool {
    matches!(size, DESC_V1 | DESC_V2 | DESC_V3)
}

// D3DCAPS9's fields (dword offsets).
const C9_DEVCAPS: usize = 7;
const C9_MISC: usize = 8;
const C9_RASTER: usize = 9;
const C9_ZCMP: usize = 10;
const C9_SRCBLEND: usize = 11;
const C9_DESTBLEND: usize = 12;
const C9_ALPHACMP: usize = 13;
const C9_SHADE: usize = 14;
const C9_TEXTURE: usize = 15;
const C9_TEXFILTER: usize = 16;
const C9_TEXADDRESS: usize = 19;
const C9_LINECAPS: usize = 21;
const C9_MAXTEXW: usize = 22;
const C9_MAXTEXH: usize = 23;
const C9_MAXREPEAT: usize = 25;
const C9_MAXASPECT: usize = 26;
const C9_MAXANISO: usize = 27;
const C9_GUARD: usize = 29; // 4 floats, then ExtentsAdjust
const C9_EXTENTS: usize = 33;
const C9_STENCIL: usize = 34;
const C9_FVF: usize = 35;
const C9_TEXOP: usize = 36;
const C9_STAGES: usize = 37;
const C9_SIMUL: usize = 38;
const C9_MAXLIGHTS: usize = 40;

/// D3DCAPS9 of the Direct3D 9 device (d3d9 device_caps, written to scratch guest memory).
fn caps9(ctx: &mut Context) -> [u32; 76] {
    let at = heap_alloc(ctx, 304);
    crate::d3d9::device_caps(ctx, at);
    let c = rd_words::<76>(ctx, at).unwrap_or([0; 76]);
    heap_free(ctx, at);
    c
}

// provenance: wine-port dlls/ddraw/ddraw.c ddraw_get_d3dcaps (LGPL-2.1-or-later)
/// Wine: ddraw_get_d3dcaps then ddraw_d3dcaps1_from_7: the D3DDEVICEDESC (full size).
pub fn device_desc(ctx: &mut Context) -> Desc {
    let w = caps9(ctx);
    let g = |i: usize| w.get(i).copied().unwrap_or(0);
    let mut d: Desc = [0; 63];
    let mut set = |i: usize, v: u32| {
        if let Some(x) = d.get_mut(i) {
            *x = v;
        }
    };
    // ddraw_get_d3dcaps: the caps Direct3D 7 has.
    let devcaps = g(C9_DEVCAPS)
        & (0x1
            | 0x2
            | 0x4
            | 0x8
            | 0x10
            | 0x20
            | 0x40
            | 0x80
            | 0x100
            | 0x200
            | 0x400
            | 0x800
            | 0x1000
            | 0x2000
            | 0x4000
            | 0x8000
            | 0x1_0000
            | 0x2_0000
            | 0x8_0000);
    let misc = g(C9_MISC) & 0x7f;
    let mut raster = g(C9_RASTER)
        & (0x1
            | 0x2
            | 0x4
            | 0x8
            | 0x10
            | 0x20
            | 0x40
            | 0x80
            | 0x100
            | 0x200
            | 0x400
            | 0x800
            | 0x1000
            | 0x2000
            | 0x8000
            | 0x1_0000
            | 0x2_0000
            | 0x4_0000
            | 0x8_0000
            | 0x10_0000
            | 0x20_0000
            | 0x0400_0000);
    // WINED3DPRASTERCAPS_DEPTHBIAS -> D3DPRASTERCAPS_ZBIAS.
    if raster & 0x0400_0000 != 0 {
        raster = (raster | 0x4000) & !0x0400_0000;
    }
    // WINED3DLINECAPS_ANTIALIAS.
    if g(C9_LINECAPS) & 0x20 != 0 {
        raster |= 0x1000;
    }
    let zcmp = g(C9_ZCMP) & 0xff;
    let srcblend = g(C9_SRCBLEND) & 0x1fff;
    let destblend = g(C9_DESTBLEND) & 0x1fff;
    let alphacmp = g(C9_ALPHACMP) & 0xff;
    let shade = g(C9_SHADE) & 0x1f_ffff;
    let mut texture = g(C9_TEXTURE)
        & (0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x100 | 0x400 | 0x800 | 0x1000);
    let texfilter = g(C9_TEXFILTER)
        & (0x1
            | 0x2
            | 0x4
            | 0x8
            | 0x10
            | 0x20
            | 0x100
            | 0x200
            | 0x400
            | 0x1_0000
            | 0x2_0000
            | 0x0100_0000
            | 0x0200_0000
            | 0x0400_0000
            | 0x0800_0000
            | 0x1000_0000);
    let texaddress = g(C9_TEXADDRESS) & 0x1f;
    if texture & 0x2 == 0 {
        // "DirectX7 always has the np2 flag set" (Wine).
        texture |= 0x2 | 0x100;
    }
    // D3DPTBLENDCAPS ADD, MODULATEMASK, COPY, DECAL, DECALALPHA, DECALMASK, MODULATE,
    // MODULATEALPHA.
    let texblend = 0x80 | 0x20 | 0x40 | 0x1 | 0x4 | 0x10 | 0x2 | 0x8;
    let prim = [
        56, misc, raster, zcmp, srcblend, destblend, alphacmp, shade, texture, texfilter, texblend,
        texaddress, 32, 32,
    ];
    // ddraw_d3dcaps1_from_7.
    set(0, DESC_V3);
    // D3DDD_ COLORMODEL .. MAXVERTEXCOUNT.
    set(
        1,
        0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400,
    );
    set(2, D3DCOLOR_RGB);
    set(3, devcaps);
    set(4, 8); // dtcTransformCaps: dwSize, D3DTRANSFORMCAPS_CLIP
    set(5, 1);
    set(6, 1); // bClipping
    // dlcLightingCaps: DIRECTIONAL | PARALLELPOINT | POINT | SPOT, D3DLIGHTINGMODEL_RGB.
    set(7, 16);
    set(8, 0x4 | 0x8 | 0x1 | 0x2);
    set(9, 1);
    set(10, g(C9_MAXLIGHTS));
    for (i, v) in prim.iter().enumerate() {
        set(i.wrapping_add(11), *v);
        set(i.wrapping_add(25), *v);
    }
    set(39, 0x400 | 0x200 | 0x100); // DDBD_16 | DDBD_24 | DDBD_32
    set(40, 0x400 | 0x200); // DDBD_16 | DDBD_24
    set(41, 0); // dwMaxBufferSize
    set(42, 2048); // dwMaxVertexCount (Wine: 2048, as Windows 9x drivers)
    set(43, 1);
    set(44, 1);
    set(45, g(C9_MAXTEXW));
    set(46, g(C9_MAXTEXH));
    set(47, 1); // stipple min/max
    set(48, 1);
    set(49, 32);
    set(50, 32);
    set(51, g(C9_MAXREPEAT));
    set(52, g(C9_MAXASPECT));
    set(53, g(C9_MAXANISO));
    for i in 0..4usize {
        set(i.wrapping_add(54), g(C9_GUARD.wrapping_add(i)));
    }
    set(58, g(C9_EXTENTS));
    set(59, g(C9_STENCIL) & 0xff);
    set(60, g(C9_FVF));
    set(
        61,
        g(C9_TEXOP)
            & (0x1
                | 0x2
                | 0x4
                | 0x8
                | 0x10
                | 0x20
                | 0x40
                | 0x80
                | 0x100
                | 0x200
                | 0x400
                | 0x1000
                | 0x2000
                | 0x4000
                | 0x8000
                | 0x1_0000
                | 0x2_0000
                | 0x4_0000
                | 0x8_0000
                | 0x10_0000
                | 0x20_0000
                | 0x40_0000
                | 0x80_0000),
    );
    set(62, (g(C9_STAGES) & 0xffff) | (g(C9_SIMUL) & 0xffff) << 16);
    d
}

// D3DDEVICEDESC dword indices touched by enum_devices_d3d3.
const FLAGS: usize = 1;
const COLOR_MODEL: usize = 2;
const DEVCAPS: usize = 3;
const LINE_TEXCAPS: usize = 11 + 8;
pub(crate) const TRI_TEXCAPS: usize = 25 + 8;
const TRANSFORM_CAPS: usize = 5;
const CLIPPING: usize = 6;
const LIGHT_CAPS: usize = 8;
const LIGHT_MODEL: usize = 9;
const MAX_VERTEX_COUNT: usize = 42;

/// A D3DDEVICEDESC with only its sizes set: dwSize, and the dwSize of dtcTransformCaps (8),
/// dlcLightingCaps (16), dpcLineCaps and dpcTriCaps (56 each).
fn empty_desc(desc_size: u32) -> Desc {
    let mut d: Desc = [0; 63];
    d[0] = desc_size;
    d[4] = 8;
    d[7] = 16;
    d[11] = 56;
    d[25] = 56;
    d
}

// provenance: wine-port dlls/ddraw/ddraw.c enum_devices_d3d3 (LGPL-2.1-or-later)
/// Wine: enum_devices_d3d3 (dlls/ddraw/ddraw.c) for IDirect3D (version 1) and IDirect3D2 (2):
/// the Ramp device (versions 1 and 2), the RGB emulation device and the HAL device, each as
/// (short name, GUID name, device name, HAL description, HEL description).
///
/// MS-behaviour delta (todo_wine in ddraw1.c, ddraw2.c and ddraw4.c
/// test_enum_devices_caps_callback, where the tests carry Windows' values): the software
/// devices' HAL descriptions are empty but for the sizes, the RGB HEL's flags and device caps
/// and the HAL device's HEL are Windows' (see below), not Wine's copies of the HAL caps.
pub(crate) fn devices(
    ctx: &mut Context,
    version: u32,
    desc_size: u32,
) -> Vec<(&'static str, &'static str, &'static [u8], Desc, Desc)> {
    let mut base = device_desc(ctx);
    base[0] = desc_size;
    // HWTRANSFORMANDLIGHT | DRAWPRIMITIVES2EX | HWRASTERIZATION.
    let hw = 0x1_0000 | 0x8000 | 0x8_0000;
    let mut hel = base;
    hel[DEVCAPS] &= !hw;
    // Windows (ddraw1.c/ddraw2.c/ddraw4.c test_enum_devices_caps_callback, todo_wine in Wine):
    // a software device's HAL description is empty but for the structure sizes.
    let empty = empty_desc(desc_size);
    let mut out = vec![];
    if version <= 2 {
        let mut hel_r = hel;
        hel_r[COLOR_MODEL] = D3DCOLOR_MONO;
        out.push((
            "ramp",
            "IID_IDirect3DRampDevice",
            &b"Ramp Emulation"[..],
            empty,
            hel_r,
        ));
    }
    hel[COLOR_MODEL] = D3DCOLOR_RGB;
    // Windows' RGB HEL: FLOATTLVERTEX | EXECUTESYSTEMMEMORY | TLVERTEXSYSTEMMEMORY |
    // TEXTURESYSTEMMEMORY | DRAWPRIMTLVERTEX as its device caps, with SORTINCREASINGZ |
    // SORTEXACT before IDirect3D3 (ddraw1.c, ddraw2.c); every D3DDD_* flag, LINECAPS only
    // from IDirect3D3 on (ddraw4.c).
    let (flags, sort) = if version <= 2 {
        (0x7ff & !0x20, 0x2 | 0x8)
    } else {
        (0x7ff, 0)
    };
    hel[FLAGS] = flags;
    hel[DEVCAPS] = 0x1 | 0x10 | 0x40 | 0x100 | 0x400 | sort;
    out.push((
        "rgb",
        "IID_IDirect3DRGBDevice",
        &b"RGB Emulation"[..],
        empty,
        hel,
    ));
    let hal = base;
    // Windows' HAL device HEL: COLORMODEL | DEVCAPS | TRANSFORMCAPS | LIGHTINGCAPS | BCLIPPING,
    // device caps FLOATTLVERTEX, transform caps CLIP, clipping, the lighting caps without a
    // light count, empty primitive caps, no bit depths, and nothing past dwMaxVertexCount
    // (the same maximum vertex count as the HAL).
    let mut hel = empty;
    hel[FLAGS] = 0x1f;
    hel[DEVCAPS] = 0x1;
    hel[TRANSFORM_CAPS] = base[TRANSFORM_CAPS];
    hel[CLIPPING] = base[CLIPPING];
    hel[LIGHT_CAPS] = base[LIGHT_CAPS];
    hel[LIGHT_MODEL] = base[LIGHT_MODEL];
    hel[MAX_VERTEX_COUNT] = base[MAX_VERTEX_COUNT];
    out.push((
        "hal",
        "IID_IDirect3DHALDevice",
        &b"Direct3D HAL"[..],
        hal,
        hel,
    ));
    out
}

/// Windows' description of a device as EnumDevices hands it to the callback: Microsoft's
/// d3dim.dll (sha256 03ad13e2...) keeps each device's name and description in 256-byte
/// arrays (file offsets 0x5f57c-0x5fc8c), not Wine's "RGB Direct3D emulation" / "Wine
/// D3DDevice using WineD3D and OpenGL"; a game with a device picker shows them.
pub(crate) fn device_description(short: &str) -> &'static [u8] {
    match short {
        "ramp" => b"Microsoft Direct3D Mono(Ramp) Software Emulation",
        "rgb" => b"Microsoft Direct3D RGB Software Emulation",
        _ => b"Microsoft Direct3D Hardware acceleration through Direct3D HAL",
    }
}

// provenance: wine-port dlls/ddraw/ddraw.c enum_devices_d3d3 (LGPL-2.1-or-later)
/// Wine: enum_devices_d3d3: `devices`, each through the callback until it stops the
/// enumeration.
pub fn enum_devices(ctx: &mut Context, cb: u32, context: u32, version: u32, desc_size: u32) -> u32 {
    if cb == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let list = devices(ctx, version, desc_size);
    // Strings live in guest memory for the callback (Tomb Raider 3 writes into the
    // description, Motoracer 2 into the name): 256 bytes each, as d3dim.dll's arrays.
    let (desc, name) = (heap_alloc(ctx, 256), heap_alloc(ctx, 256));
    let descs = heap_alloc(ctx, 2 * DESC_V3);
    let guid_at = heap_alloc(ctx, 16);
    for (short, g, dev_name, h, l) in &list {
        crate::guest::write_cstr(&mut ctx.memory, desc, device_description(short));
        crate::guest::write_cstr(&mut ctx.memory, name, dev_name);
        crate::guest::write_bytes(&mut ctx.memory, guid_at, &guid(g));
        wr_words(ctx, descs, h);
        wr_words(ctx, descs.wrapping_add(DESC_V3), l);
        let r = crate::ddraw::without_api_lock(|| {
            ctx.call_guest(
                runtime::Cont(Context::enter_func, cb),
                &[
                    guid_at,
                    desc,
                    name,
                    descs,
                    descs.wrapping_add(DESC_V3),
                    context,
                ],
            )
        });
        if r != 1 {
            // D3DENUMRET_CANCEL
            break;
        }
    }
    heap_free(ctx, guid_at);
    heap_free(ctx, descs);
    heap_free(ctx, desc);
    heap_free(ctx, name);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/ddraw.c ddraw_find_device (LGPL-2.1-or-later)
/// Wine: ddraw_find_device: `guids` the version's devices, `desc_size` what it writes as
/// dwSize (not necessarily the structure's size, as Windows).
pub fn find_device(ctx: &mut Context, fds: u32, fdr: u32, guids: &[&str], desc_size: u32) -> u32 {
    if fds == 0 || fdr == 0 {
        return DDERR_INVALIDPARAMS;
    }
    // D3DFINDDEVICESEARCH { dwSize, dwFlags, bHardware, dcmColorModel, guid, dwCaps, dpcPrimCaps }
    // is 4 * 4 + 16 + 4 + 56 = 92 bytes.
    let (Some(fds_size), Some(fds_flags), Some(fdr_size)) =
        (rd(ctx, fds), rd(ctx, fds.wrapping_add(4)), rd(ctx, fdr))
    else {
        return DDERR_INVALIDPARAMS;
    };
    if fds_size != 92 {
        return DDERR_INVALIDPARAMS;
    }
    // D3DFINDDEVICERESULT: dwSize, guid, then two descriptions of v1, v2 or v3 size.
    let (v1, v2, v3) = (
        4 + 16 + 2 * DESC_V1,
        4 + 16 + 2 * DESC_V2,
        4 + 16 + 2 * DESC_V3,
    );
    if fdr_size != v3 && fdr_size != v2 && fdr_size != v1 {
        return DDERR_INVALIDPARAMS;
    }
    if fds_flags & 2 != 0 {
        // D3DFDS_GUID
        let Some(g) = guid_at(ctx, fds.wrapping_add(16)) else {
            return DDERR_INVALIDPARAMS;
        };
        let known = g == IID_D3DDEVICE_WINED3D || guids.iter().any(|n| guid(n) == g);
        if !known {
            return DDERR_NOTFOUND;
        }
    }
    let mut d = device_desc(ctx);
    d[0] = desc_size;
    crate::guest::write_bytes(&mut ctx.memory, fdr.wrapping_add(4), &IID_D3DDEVICE_WINED3D);
    // fdr_size is one of v1, v2, v3 (checked above), each above 20.
    let each = fdr_size.saturating_sub(20) >> 1;
    let words = each as usize >> 2;
    let part = d.get(..words).unwrap_or(&d);
    wr_words(ctx, fdr.wrapping_add(20), part);
    wr_words(ctx, fdr.wrapping_add(20).wrapping_add(each), part);
    D3D_OK
}

/// Wine's FormatList in d3d_device2_EnumTextureFormats: the formats a texture can have,
/// offered when the Direct3D 9 device can sample them.
pub const TEXTURE_FORMATS: [u32; 8] = [
    crate::d3d9::fmt::X1R5G5B5,
    crate::d3d9::fmt::A1R5G5B5,
    crate::d3d9::fmt::A4R4G4B4,
    crate::d3d9::fmt::R5G6B5,
    crate::d3d9::fmt::X8R8G8B8,
    crate::d3d9::fmt::A8R8G8B8,
    crate::d3d9::fmt::R3G3B2,
    crate::d3d9::fmt::P8,
];

// provenance: wine-port dlls/ddraw/ddraw.c d3d_device2_EnumTextureFormats (LGPL-2.1-or-later)
/// Wine: d3d_device2_EnumTextureFormats: a DDSURFACEDESC (DDSD_PIXELFORMAT | DDSD_CAPS,
/// DDSCAPS_TEXTURE) per format, until the callback answers other than DDENUMRET_OK.
pub fn enum_texture_formats(ctx: &mut Context, cb: u32, context: u32) -> u32 {
    if cb == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let sd = heap_alloc(ctx, 108);
    for f in TEXTURE_FORMATS {
        if f != crate::d3d9::fmt::P8 && crate::d3d9::format::gl_format(f).is_none() {
            continue;
        }
        if let Some(b) = crate::guest::bytes_mut(&mut ctx.memory, sd, 108) {
            b.fill(0);
        }
        wr(ctx, sd, 108);
        wr(ctx, sd.wrapping_add(4), 0x1000 | 0x1); // DDSD_PIXELFORMAT | DDSD_CAPS
        wr_words(ctx, sd.wrapping_add(72), &crate::d3d6::pf_of_format(f));
        wr(ctx, sd.wrapping_add(104), DDSCAPS_TEXTURE);
        let r = crate::ddraw::without_api_lock(|| {
            ctx.call_guest(runtime::Cont(Context::enter_func, cb), &[sd, context])
        });
        if r != 1 {
            break;
        }
    }
    heap_free(ctx, sd);
    D3D_OK
}

/// Wine's depth formats in d3d7_EnumZBufferFormats that the Direct3D 9 device has (16-bit
/// first, which Wine keeps for BattleZone II): D16, X8D24 and D24S8. Wine's S1D15, S4X4D24 and
/// D32 aren't offered: a driver lists the formats its hardware has, and these three are what
/// the d3d9 backend makes depth buffers of.
pub const DEPTH_FORMATS: [u32; 3] = [
    crate::d3d9::fmt::D16,
    crate::d3d9::fmt::D24X8,
    crate::d3d9::fmt::D24S8,
];

// provenance: wine-port dlls/ddraw/ddraw.c d3d7_EnumZBufferFormats, dlls/ddraw/device.c d3d_device7_EnumTextureFormats (LGPL-2.1-or-later)
/// Wine: d3d7_EnumZBufferFormats and d3d_device7_EnumTextureFormats: a DDPIXELFORMAT (dwSize
/// set, the rest from the format) per format the Direct3D 9 device has, to an
/// LPD3DENUMPIXELFORMATSCALLBACK, until it answers other than DDENUMRET_OK. A NULL callback is
/// DDERR_INVALIDPARAMS.
pub fn enum_pixel_formats(ctx: &mut Context, formats: &[u32], cb: u32, context: u32) -> u32 {
    enum_pixel_formats_then(ctx, formats, None, cb, context)
}

/// Wine's d3d7_EnumZBufferFormats tail: X8D24 again with dwZBufferBitDepth 24, after the list
/// (unless the callback stopped it), its answer ignored ("Some games expect 24", Wine bug 22434).
const X8D24_AS_24: [u32; 8] = [32, 0x400, 0, 24, 0, 0x00ff_ffff, 0, 0];

// provenance: wine-port dlls/ddraw/ddraw.c d3d7_EnumZBufferFormats (LGPL-2.1-or-later)
/// IDirect3D3::EnumZBufferFormats: DEPTH_FORMATS, then the 24-bit X8D24 entry. Wine's S1D15,
/// S4X4D24 and D32 aren't offered (logged as faked).
pub fn enum_z_formats(ctx: &mut Context, cb: u32, context: u32) -> u32 {
    if cb != 0 {
        crate::faked::faked!(
            "d3dim",
            "IDirect3D3::EnumZBufferFormats: S1D15, S4X4D24 and D32 not offered (Wine lists them when wined3d has them)"
        );
    }
    enum_pixel_formats_then(ctx, &DEPTH_FORMATS, Some(X8D24_AS_24), cb, context)
}

/// enum_pixel_formats, and `then` once more after the list when the callback didn't stop it.
fn enum_pixel_formats_then(
    ctx: &mut Context,
    formats: &[u32],
    then: Option<[u32; 8]>,
    cb: u32,
    context: u32,
) -> u32 {
    if cb == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let pf = heap_alloc(ctx, 32);
    for &f in formats {
        let words = crate::d3d6::pf_of_format(f);
        // A colour format the GPU can't sample isn't offered (as d3d_device2_EnumTextureFormats
        // above); depth formats are the backend's own.
        let depth = words.get(1).is_some_and(|flags| flags & 0x400 != 0); // DDPF_ZBUFFER
        if !depth && f != crate::d3d9::fmt::P8 && crate::d3d9::format::gl_format(f).is_none() {
            continue;
        }
        wr_words(ctx, pf, &words);
        let r = crate::ddraw::without_api_lock(|| {
            ctx.call_guest(runtime::Cont(Context::enter_func, cb), &[pf, context])
        });
        if r != 1 {
            heap_free(ctx, pf);
            return D3D_OK;
        }
    }
    if let Some(words) = then {
        wr_words(ctx, pf, &words);
        crate::ddraw::without_api_lock(|| {
            ctx.call_guest(runtime::Cont(Context::enter_func, cb), &[pf, context]);
        });
    }
    heap_free(ctx, pf);
    D3D_OK
}
