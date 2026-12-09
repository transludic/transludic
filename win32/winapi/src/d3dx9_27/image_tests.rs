// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// Case tables taken from Wine's tests, row for row. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/tests/surface.c:
//   Copyright 2009 Tony Wasserka
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).

//! Image files through D3DXGetImageInfoFromFileInMemory and D3DXLoadSurfaceFromFileInMemory:
//! Wine's checks (dlls/d3dx9_36/tests/surface.c test_D3DXGetImageInfo, test_dds_header_handling,
//! test_tga_header_handling, test_load_surface_from_tga and test_D3DXLoadSurface's file
//! loads) with its embedded images (image_test_data.rs).

use super::image::D3DXERR_INVALIDDATA;
use super::image_test_data::*;
use super::*;
use crate::d3d9::{self, IDirect3DSurface9};
use crate::test_util::{context, in_own_process};
use runtime::Context;

pub(super) const FILE: u32 = 0x40_0000;
const INFO: u32 = 0x3000;
const RECT: u32 = 0x3040;
const LOCKED: u32 = 0x3060;

const D3DFMT_R8G8B8: u32 = 20;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DFMT_R5G6B5: u32 = 23;
const D3DFMT_X1R5G5B5: u32 = 24;
const D3DFMT_A1R5G5B5: u32 = 25;
const D3DFMT_A4R4G4B4: u32 = 26;
const D3DFMT_R3G3B2: u32 = 27;
const D3DFMT_A8: u32 = 28;
const D3DFMT_A8R3G3B2: u32 = 29;
const D3DFMT_X4R4G4B4: u32 = 30;
const D3DFMT_A2B10G10R10: u32 = 31;
const D3DFMT_A8B8G8R8: u32 = 32;
const D3DFMT_X8B8G8R8: u32 = 33;
const D3DFMT_G16R16: u32 = 34;
const D3DFMT_A2R10G10B10: u32 = 35;
const D3DFMT_A16B16G16R16: u32 = 36;
const D3DFMT_A8P8: u32 = 40;
const D3DFMT_P8: u32 = 41;
const D3DFMT_L8: u32 = 50;
const D3DFMT_A8L8: u32 = 51;
const D3DFMT_A4L4: u32 = 52;
const D3DFMT_V8U8: u32 = 60;
const D3DFMT_X8L8V8U8: u32 = 62;
const D3DFMT_Q8W8V8U8: u32 = 63;
const D3DFMT_V16U16: u32 = 64;
const D3DFMT_A2W10V10U10: u32 = 67;
const D3DFMT_L16: u32 = 81;
const D3DFMT_Q16W16V16U16: u32 = 110;
const D3DFMT_R16F: u32 = 111;
const D3DFMT_G16R16F: u32 = 112;
const D3DFMT_A16B16G16R16F: u32 = 113;
const D3DFMT_R32F: u32 = 114;
const D3DFMT_G32R32F: u32 = 115;
const D3DFMT_A32B32G32R32F: u32 = 116;
const D3DFMT_CXV8U8: u32 = 117;

const fn cc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

const DDS_PF_ALPHA: u32 = 0x1;
const DDS_PF_ALPHA_ONLY: u32 = 0x2;
const DDS_PF_FOURCC: u32 = 0x4;
const DDS_PF_INDEXED: u32 = 0x20;
const DDS_PF_RGB: u32 = 0x40;
const DDS_PF_LUMINANCE: u32 = 0x20000;
const DDS_PF_BUMPLUMINANCE: u32 = 0x40000;
const DDS_PF_BUMPDUDV: u32 = 0x80000;
const DDSD_CAPS: u32 = 0x1;
const DDSD_HEIGHT: u32 = 0x2;
const DDSD_WIDTH: u32 = 0x4;
const DDSD_PITCH: u32 = 0x8;
const DDSD_PIXELFORMAT: u32 = 0x1000;
const DDSD_MIPMAPCOUNT: u32 = 0x2_0000;
const DDSD_LINEARSIZE: u32 = 0x8_0000;
const DDSD_DEPTH: u32 = 0x80_0000;
const DDSCAPS_TEXTURE: u32 = 0x1000;
const DDSCAPS_COMPLEX: u32 = 0x8;
const DDSCAPS2_CUBEMAP: u32 = 0x200;
const DDSCAPS2_CUBEMAP_POSITIVEX: u32 = 0x400;
const DDSCAPS2_CUBEMAP_ALLFACES: u32 = 0xfc00;
const DDSCAPS2_VOLUME: u32 = 0x20_0000;

/// A test process with a 16 MiB guest and a heap from 1 MiB up (textures need room).
pub(super) fn big_context() -> Context {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x100_0000);
    ctx.memory.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x2f_0000);
    // com::new_object looks vtables up in the program's layout, which a unit test has none
    // of: any address will do, nothing calls through them here.
    unsafe {
        d3d9::IDirect3DSurface9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVolume9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DTexture9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DCubeTexture9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVolumeTexture9::VTABLE = crate::test_util::RET;
        ID3DXBuffer::VTABLE = crate::test_util::RET;
    }
    ctx
}

/// The file at FILE, `len` bytes of it (default: all of it).
pub(super) fn put(ctx: &mut Context, data: &[u8]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, FILE, data));
}

/// D3DXGetImageInfoFromFileInMemory of the first `len` bytes of `data`.
fn info(ctx: &mut Context, data: &[u8], len: usize) -> Result<[u32; 7], u32> {
    put(ctx, data);
    ctx.memory.write(INFO, [0u32; 7]);
    match D3DXGetImageInfoFromFileInMemory(ctx, FILE, len as u32, INFO) {
        S_OK => Ok(ctx.memory.read(INFO)),
        hr => Err(hr),
    }
}

fn info_all(ctx: &mut Context, data: &[u8]) -> Result<[u32; 7], u32> {
    info(ctx, data, data.len())
}

/// Wine's fill_dds_header: a 4x4 X8R8G8B8 texture, with 'DDS ' in front.
fn dds_header() -> [u32; 32] {
    let mut h = [0u32; 32];
    h[0] = cc(b"DDS ");
    h[1] = 124;
    h[2] = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_PIXELFORMAT;
    h[3] = 4;
    h[4] = 4;
    h[19] = 32;
    h[20] = DDS_PF_RGB;
    h[22] = 32;
    h[23] = 0xff0000;
    h[24] = 0x00ff00;
    h[25] = 0x0000ff;
    h[27] = DDSCAPS_TEXTURE;
    h
}

fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// check_dds_pixel_format_image_info: a 4x4 DDS of the pixel format (with room for a palette
/// and 256 bytes of pixels), then again with the fields the format doesn't use set to ~0.
fn check_pf(ctx: &mut Context, pf: [u32; 7], want: Result<u32, u32>) {
    let [mut flags, mut fourcc, mut bpp, mut r, mut g, mut b, mut a] = pf;
    for round in 0..2 {
        let mut h = dds_header();
        h[20] = flags;
        h[21] = fourcc;
        h[22] = bpp;
        h[23] = r;
        h[24] = g;
        h[25] = b;
        h[26] = a;
        let mut file = bytes(&h);
        file.resize(128 + 1024 + 256, 0);
        let got = info_all(ctx, &file).map(|i| i[4]);
        assert_eq!(got, want, "{pf:x?} round {round}");
        let x = u32::MAX;
        if flags & DDS_PF_FOURCC != 0 {
            (r, g, b, a, bpp, flags) = (x, x, x, x, x, x);
        } else if flags & (DDS_PF_INDEXED | DDS_PF_ALPHA) == DDS_PF_INDEXED | DDS_PF_ALPHA {
            (r, g, b, fourcc) = (x, x, x, x);
        } else if flags & DDS_PF_INDEXED != 0 {
            (r, g, b, a, fourcc) = (x, x, x, x, x);
        } else if flags & (DDS_PF_RGB | DDS_PF_ALPHA) == DDS_PF_RGB | DDS_PF_ALPHA {
            fourcc = x;
        } else if flags & DDS_PF_RGB != 0 {
            (fourcc, a) = (x, x);
        } else if flags & (DDS_PF_LUMINANCE | DDS_PF_ALPHA) == DDS_PF_LUMINANCE | DDS_PF_ALPHA {
            (g, b, fourcc) = (x, x, x);
        } else if flags & DDS_PF_LUMINANCE != 0 {
            (g, b, a, fourcc) = (x, x, x, x);
        } else if flags & DDS_PF_ALPHA_ONLY != 0 {
            (r, g, b, fourcc) = (x, x, x, x);
        } else if flags & DDS_PF_BUMPDUDV != 0 {
            fourcc = x;
        } else if flags & DDS_PF_BUMPLUMINANCE != 0 {
            (fourcc, a) = (x, x);
        }
    }
// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXGetImageInfo check_dds_pixel_format list (lines 706-1140) (LGPL-2.1-or-later)
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c [test_dds_header_handling, pixel formats] (LGPL-2.1-or-later)
/// test_D3DXGetImageInfo's check_dds_pixel_format list (the L6V5U5 one Wine fails is left
/// out) and ATI1/ATI2, which d3dx9 refuses.
#[test]
fn dds_pixel_formats() {
    in_own_process(concat!(module_path!(), "::dds_pixel_formats"), || {
        let mut ctx = big_context();
        let f = DDS_PF_FOURCC;
        #[rustfmt::skip]
        let cases: &[([u32; 7], u32)] = &[
            ([f, cc(b"DXT1"), 0, 0, 0, 0, 0], cc(b"DXT1")),
            ([f, cc(b"DXT2"), 0, 0, 0, 0, 0], cc(b"DXT2")),
            ([f, cc(b"DXT3"), 0, 0, 0, 0, 0], cc(b"DXT3")),
            ([f, cc(b"DXT4"), 0, 0, 0, 0, 0], cc(b"DXT4")),
            ([f, cc(b"DXT5"), 0, 0, 0, 0, 0], cc(b"DXT5")),
            ([f, cc(b"RGBG"), 0, 0, 0, 0, 0], cc(b"RGBG")),
            ([f, cc(b"GRGB"), 0, 0, 0, 0, 0], cc(b"GRGB")),
            ([f, cc(b"UYVY"), 0, 0, 0, 0, 0], cc(b"UYVY")),
            ([f, cc(b"YUY2"), 0, 0, 0, 0, 0], cc(b"YUY2")),
            ([f, D3DFMT_A16B16G16R16, 0, 0, 0, 0, 0], D3DFMT_A16B16G16R16),
            ([f, D3DFMT_Q16W16V16U16, 0, 0, 0, 0, 0], D3DFMT_Q16W16V16U16),
            ([f, D3DFMT_R16F, 0, 0, 0, 0, 0], D3DFMT_R16F),
            ([f, D3DFMT_G16R16F, 0, 0, 0, 0, 0], D3DFMT_G16R16F),
            ([f, D3DFMT_A16B16G16R16F, 0, 0, 0, 0, 0], D3DFMT_A16B16G16R16F),
            ([f, D3DFMT_R32F, 0, 0, 0, 0, 0], D3DFMT_R32F),
            ([f, D3DFMT_G32R32F, 0, 0, 0, 0, 0], D3DFMT_G32R32F),
            ([f, D3DFMT_A32B32G32R32F, 0, 0, 0, 0, 0], D3DFMT_A32B32G32R32F),
            ([f, D3DFMT_CXV8U8, 0, 0, 0, 0, 0], D3DFMT_CXV8U8),
            ([DDS_PF_RGB, 0, 16, 0xf800, 0x07e0, 0x001f, 0], D3DFMT_R5G6B5),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x7c00, 0x03e0, 0x001f, 0x8000], D3DFMT_A1R5G5B5),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x0f00, 0x00f0, 0x000f, 0xf000], D3DFMT_A4R4G4B4),
            ([DDS_PF_RGB, 0, 8, 0xe0, 0x1c, 0x03, 0], D3DFMT_R3G3B2),
            ([DDS_PF_ALPHA_ONLY, 0, 8, 0, 0, 0, 0xff], D3DFMT_A8),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 16, 0x00e0, 0x001c, 0x0003, 0xff00], D3DFMT_A8R3G3B2),
            ([DDS_PF_RGB, 0, 16, 0xf00, 0x0f0, 0x00f, 0], D3DFMT_X4R4G4B4),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000], D3DFMT_A2B10G10R10),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x000003ff, 0x000ffc00, 0x3ff00000, 0xc0000000], D3DFMT_A2R10G10B10),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x00ff0000, 0x0000ff00, 0x000000ff, 0xff000000], D3DFMT_A8R8G8B8),
            ([DDS_PF_RGB | DDS_PF_ALPHA, 0, 32, 0x000000ff, 0x0000ff00, 0x00ff0000, 0xff000000], D3DFMT_A8B8G8R8),
            ([DDS_PF_RGB, 0, 32, 0xff0000, 0x00ff00, 0x0000ff, 0], D3DFMT_X8R8G8B8),
            ([DDS_PF_RGB, 0, 32, 0x0000ff, 0x00ff00, 0xff0000, 0], D3DFMT_X8B8G8R8),
            ([DDS_PF_RGB, 0, 24, 0xff0000, 0x00ff00, 0x0000ff, 0], D3DFMT_R8G8B8),
            ([DDS_PF_RGB, 0, 32, 0x0000ffff, 0xffff0000, 0, 0], D3DFMT_G16R16),
            ([DDS_PF_LUMINANCE, 0, 8, 0xff, 0, 0, 0], D3DFMT_L8),
            ([DDS_PF_LUMINANCE, 0, 16, 0xffff, 0, 0, 0], D3DFMT_L16),
            ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 16, 0x00ff, 0, 0, 0xff00], D3DFMT_A8L8),
            ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 8, 0x00ff, 0, 0, 0xff00], D3DFMT_A8L8),
            ([DDS_PF_LUMINANCE | DDS_PF_ALPHA, 0, 8, 0x0f, 0, 0, 0xf0], D3DFMT_A4L4),
            ([DDS_PF_BUMPDUDV, 0, 16, 0x00ff, 0xff00, 0, 0], D3DFMT_V8U8),
            ([DDS_PF_BUMPDUDV, 0, 32, 0x0000ffff, 0xffff0000, 0, 0], D3DFMT_V16U16),
            ([DDS_PF_BUMPDUDV, 0, 32, 0xff, 0xff00, 0x00ff0000, 0xff000000], D3DFMT_Q8W8V8U8),
            ([DDS_PF_BUMPDUDV | DDS_PF_ALPHA, 0, 32, 0x3ff00000, 0x000ffc00, 0x000003ff, 0xc0000000], D3DFMT_A2W10V10U10),
            ([DDS_PF_BUMPLUMINANCE, 0, 32, 0x0000ff, 0x00ff00, 0xff0000, 0], D3DFMT_X8L8V8U8),
            ([DDS_PF_INDEXED, 0, 8, 0, 0, 0, 0], D3DFMT_P8),
            ([DDS_PF_INDEXED | DDS_PF_ALPHA, 0, 16, 0, 0, 0, 0xff00], D3DFMT_A8P8),
        ];
        for (pf, want) in cases {
            check_pf(&mut ctx, *pf, Ok(*want));
        }
        for fourcc in [cc(b"ATI1"), cc(b"ATI2")] {
            check_pf(
                &mut ctx,
                [f, fourcc, 0, 0, 0, 0, 0],
                Err(D3DXERR_INVALIDDATA),
            );
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c [test_dds_header_handling] (LGPL-2.1-or-later)
/// test_dds_header_handling: the file sizes DDS headers need (pitch and linear size ignored,
/// mip levels counted, uint32 overflow as Wine), and the resource type rules.
#[test]
fn dds_header_handling() {
    in_own_process(concat!(module_path!(), "::dds_header_handling"), || {
        let mut ctx = big_context();
        let argb = [
            DDS_PF_RGB | DDS_PF_ALPHA,
            0,
            32,
            0x00ff0000,
            0x0000ff00,
            0x000000ff,
            0xff000000,
        ];
        let xrgb = [DDS_PF_RGB, 0, 32, 0xff0000, 0x00ff00, 0x0000ff, 0];
        let rgb = [DDS_PF_RGB, 0, 24, 0xff0000, 0x00ff00, 0x0000ff, 0];
        let dxt = |s: &[u8; 4]| [DDS_PF_FOURCC, cc(s), 0, 0, 0, 0, 0];
        let ok = |m: u32| Ok::<u32, u32>(m);
        let bad: Result<u32, u32> = Err(D3DXERR_INVALIDDATA);
        let (p, l, m) = (DDSD_PITCH, DDSD_LINEARSIZE, DDSD_MIPMAPCOUNT);
        // (pixel format, flags, width, height, pitch, mip levels, pixel data size, result).
        #[rustfmt::skip]
        let tests: Vec<([u32; 7], u32, u32, u32, u32, u32, u32, Result<u32, u32>)> = vec![
            (argb, 0, 4, 4, 0, 0, 63, bad),
            (argb, p, 4, 4, 0, 0, 64, ok(1)),
            (argb, p, 4, 4, 1, 0, 64, ok(1)),
            (argb, p, 4, 4, 2, 0, 64, ok(1)),
            (argb, p, 4, 4, 3, 0, 64, ok(1)),
            (argb, p, 4, 4, 4, 0, 64, ok(1)),
            (argb, p, 4, 4, 16, 0, 64, ok(1)),
            (argb, p, 4, 4, 1024, 0, 64, ok(1)),
            (argb, p, 4, 4, u32::MAX, 0, 64, ok(1)),
            (dxt(b"DXT1"), 0, 4, 4, 0, 0, 7, bad),
            (dxt(b"DXT1"), l, 4, 4, 0, 0, 8, ok(1)),
            (dxt(b"DXT1"), l, 4, 4, 1, 0, 8, ok(1)),
            (dxt(b"DXT1"), l, 4, 4, 2, 0, 8, ok(1)),
            (dxt(b"DXT1"), l, 4, 4, 9, 0, 8, ok(1)),
            (dxt(b"DXT1"), l, 4, 4, 16, 0, 8, ok(1)),
            (dxt(b"DXT1"), l, 4, 4, u32::MAX, 0, 8, ok(1)),
            // (Test 16, 0x80000000 squared, is a todo_wine: Wine fails it.)
            (xrgb, 0, 0x8000100, 0x800100, 0, 0, 64, bad),
            (xrgb, 0, 0x80000001, 0x80000001, 0, 0, 4, ok(1)),
            (xrgb, 0, 0x80000001, 0x80000001, 0, 0, 3, bad),
            (rgb, 0, 256, 64, 0, 0, 49151, bad),
            (rgb, 0, 256, 64, 0, 0, 49152, ok(1)),
            (rgb, m, 256, 64, 0, 4, 65279, bad),
            (rgb, m, 256, 64, 0, 4, 65280, ok(4)),
            (rgb, m, 256, 64, 0, 9, 65540, bad),
            (rgb, m, 256, 64, 0, 9, 65541, ok(9)),
            (rgb, 0, 256, 256, 0, 0, 196607, bad),
            (rgb, 0, 256, 256, 0, 0, 196608, ok(1)),
            (rgb, 0, 256, 256, 0, 0, 196609, ok(1)),
            (rgb, m, 256, 256, 0, 1, 196607, bad),
            (rgb, m, 256, 256, 0, 1, 196608, ok(1)),
            (rgb, m, 256, 256, 0, 0, 196607, bad),
            (rgb, m, 256, 256, 0, 0, 196608, ok(1)),
            (rgb, m, 256, 256, 0, 0, 400000, ok(1)),
            (rgb, m, 256, 256, 0, 9, 262142, bad),
            (rgb, m, 256, 256, 0, 9, 262143, ok(9)),
            (rgb, m, 256, 256, 0, 10, 262145, bad),
            (rgb, m, 256, 256, 0, 10, 262146, ok(10)),
            (rgb, m, 256, 256, 0, 20, 262175, bad),
            (rgb, m, 256, 256, 0, 20, 262176, ok(20)),
            (dxt(b"DXT1"), 0, 256, 256, 0, 0, 32767, bad),
            (dxt(b"DXT1"), 0, 256, 256, 0, 0, 32768, ok(1)),
            (dxt(b"DXT1"), m, 256, 256, 0, 0, 32767, bad),
            (dxt(b"DXT1"), m, 256, 256, 0, 0, 32768, ok(1)),
            (dxt(b"DXT1"), m, 256, 256, 0, 9, 43703, bad),
            (dxt(b"DXT1"), m, 256, 256, 0, 9, 43704, ok(9)),
            (dxt(b"DXT1"), m, 256, 256, 0, 20, 43791, bad),
            (dxt(b"DXT1"), m, 256, 256, 0, 20, 43792, ok(20)),
            (dxt(b"DXT4"), 0, 256, 256, 0, 0, 65535, bad),
            (dxt(b"DXT4"), 0, 256, 256, 0, 0, 65536, ok(1)),
            (dxt(b"DXT4"), m, 256, 256, 0, 0, 65535, bad),
            (dxt(b"DXT4"), m, 256, 256, 0, 0, 65536, ok(1)),
            (dxt(b"DXT4"), m, 256, 256, 0, 9, 87407, bad),
            (dxt(b"DXT4"), m, 256, 256, 0, 9, 87408, ok(9)),
            (dxt(b"DXT4"), m, 256, 256, 0, 20, 87583, bad),
            (dxt(b"DXT4"), m, 256, 256, 0, 20, 87584, ok(20)),
            (dxt(b"DXT4"), m, 256, 64, 0, 4, 21759, bad),
            (dxt(b"DXT4"), m, 256, 64, 0, 4, 21760, ok(4)),
            (rgb, 0, 256, 256, 0, 0, 262146, ok(1)),
            (rgb, 0, 256, 256, 0, 2, 262146, ok(2)),
            (rgb, 0, 256, 256, 0, 9, 262146, ok(9)),
            (rgb, 0, 256, 256, 0, 10, 262146, ok(10)),
            (dxt(b"RGBG"), 0, 3, 3, 0, 0, 4 * 3 * 2, ok(1)),
            (dxt(b"GRGB"), 0, 3, 3, 0, 0, 4 * 3 * 2, ok(1)),
            (dxt(b"UYVY"), 0, 3, 3, 0, 0, 4 * 3 * 2, ok(1)),
            (dxt(b"YUY2"), 0, 3, 3, 0, 0, 4 * 3 * 2, ok(1)),
            (dxt(b"RGBG"), 0, 3, 3, 0, 0, 3 * 3 * 2, bad),
            (dxt(b"GRGB"), 0, 3, 3, 0, 0, 3 * 3 * 2, bad),
            (dxt(b"RGBG"), 0, 4, 3, 4, 1, 4 * 3 * 2, ok(1)),
            (dxt(b"GRGB"), 0, 4, 3, 4, 1, 4 * 3 * 2, ok(1)),
            (dxt(b"UYVY"), 0, 3, 3, 0, 0, 3 * 3 * 2, bad),
            (dxt(b"YUY2"), 0, 3, 3, 0, 0, 3 * 3 * 2, bad),
            (dxt(b"UYVY"), 0, 4, 3, 4, 1, 4 * 3 * 2, ok(1)),
            (dxt(b"YUY2"), 0, 4, 3, 4, 1, 4 * 3 * 2, ok(1)),
        ];
        for (i, (pf, flags, w, h, pitch, mips, size, want)) in tests.into_iter().enumerate() {
            let mut hd = dds_header();
            hd[2] |= flags;
            hd[3] = h;
            hd[4] = w;
            hd[5] = pitch;
            hd[7] = mips;
            for (k, v) in pf.iter().enumerate() {
                if let Some(slot) = hd.get_mut(20 + k) {
                    *slot = *v;
                }
            }
            let mut file = bytes(&hd);
            file.resize(128 + size as usize, 0);
            let got = info_all(&mut ctx, &file).map(|i| i[3]);
            assert_eq!(got, want, "test {i}");
        }

        // info_tests: (flags, w, h, depth, mips, caps, caps2, pixel size) -> (w, h, d, mips, type).
        let base = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_PIXELFORMAT;
        let cplx = DDSCAPS_TEXTURE | DDSCAPS_COMPLEX;
        let cube = DDSCAPS2_CUBEMAP | DDSCAPS2_CUBEMAP_ALLFACES;
        #[rustfmt::skip]
        let info_tests: [(u32, u32, u32, u32, u32, u32, u32, u32, Option<[u32; 5]>); 7] = [
            (base, 4, 4, 4, 3, 0, 0, 292, Some([4, 4, 1, 3, 3])),
            (base, 4, 4, 4, 3, cplx, DDSCAPS2_VOLUME, 292, Some([4, 4, 1, 3, 3])),
            (base | DDSD_DEPTH, 4, 4, 4, 3, 0, 0, 292, Some([4, 4, 4, 3, 4])),
            (base | DDSD_DEPTH, 4, 4, 0, 3, 0, 0, 292, Some([4, 4, 1, 3, 4])),
            (base | DDSD_DEPTH, 4, 4, 4, 3, cplx, cube, 292 * 6, Some([4, 4, 4, 3, 4])),
            (base, 4, 5, 1, 1, cplx, cube, 80 * 6, Some([4, 5, 1, 1, 5])),
            (base, 4, 4, 1, 1, cplx, DDSCAPS2_CUBEMAP | DDSCAPS2_CUBEMAP_POSITIVEX, 64 * 6, None),
        ];
        for (i, (flags, w, h, d, mips, caps, caps2, size, want)) in
            info_tests.into_iter().enumerate()
        {
            let mut hd = dds_header();
            hd[2] = flags;
            hd[3] = h;
            hd[4] = w;
            hd[5] = 16;
            hd[6] = d;
            hd[7] = mips;
            hd[27] = caps;
            hd[28] = caps2;
            let mut file = bytes(&hd);
            file.resize(128 + size as usize, 0);
            let got = info_all(&mut ctx, &file);
            match want {
                Some([w, h, d, m, t]) => {
                    assert_eq!(
                        got,
                        Ok([w, h, d, m, D3DFMT_X8R8G8B8, t, 4]),
                        "info test {i}"
                    )
                }
                None => assert_eq!(got, Err(D3DXERR_INVALIDDATA), "info test {i}"),
            }
        }
    });
}

/// A TGA header (tga_header, 18 bytes).
#[allow(clippy::too_many_arguments)]
fn tga(
    id_len: u8,
    cmap_type: u8,
    image_type: u8,
    first: u16,
    cmap_len: u16,
    entry: u8,
    w: u16,
    h: u16,
    depth: u8,
    desc: u8,
) -> Vec<u8> {
    let mut v = vec![id_len, cmap_type, image_type];
    v.extend(first.to_le_bytes());
    v.extend(cmap_len.to_le_bytes());
    v.push(entry);
    v.extend([0, 0, 0, 0]);
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.push(depth);
    v.push(desc);
    v
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c [test_tga_header_handling] (LGPL-2.1-or-later)
/// test_tga_header_handling: the header kinds, and what sizes and fields are validated.
#[test]
fn tga_header_handling() {
    in_own_process(concat!(module_path!(), "::tga_header_handling"), || {
        let mut ctx = big_context();
        let tc = 2; // IMAGETYPE_TRUECOLOR
        let cm = 1; // IMAGETYPE_COLORMAPPED
        let gs = 3; // IMAGETYPE_GRAYSCALE
        #[rustfmt::skip]
        let tests: [(u8, u8, u16, u8, u8, Option<u32>, usize); 10] = [
            (0, tc, 0, 0, 15, Some(D3DFMT_X1R5G5B5), 0),
            (0, tc, 0, 0, 16, Some(D3DFMT_A1R5G5B5), 0),
            (0, tc, 0, 0, 24, Some(D3DFMT_R8G8B8), 0),
            (0, tc, 0, 0, 32, Some(D3DFMT_A8R8G8B8), 0),
            (1, cm, 256, 15, 8, Some(D3DFMT_P8), 256 * 2),
            (1, cm, 256, 16, 8, Some(D3DFMT_P8), 256 * 2),
            (1, cm, 256, 24, 8, Some(D3DFMT_P8), 256 * 3),
            (1, cm, 256, 32, 8, Some(D3DFMT_P8), 256 * 4),
            (0, gs, 0, 0, 8, Some(D3DFMT_L8), 0),
            (0, gs, 0, 0, 16, None, 0),
        ];
        let mut buf = vec![0u8; 18 + 4096];
        let check =
            |ctx: &mut Context, buf: &[u8], len: usize, want: Option<u32>, i: usize, what: &str| {
                let got = info(ctx, buf, len);
                match want {
                    Some(f) => assert_eq!(got, Ok([4, 4, 1, 1, f, 3, 2]), "test {i} {what}"),
                    None => assert_eq!(got, Err(D3DXERR_INVALIDDATA), "test {i} {what}"),
                }
            };
        for (i, (ct, it, cl, ce, depth, want, extra)) in tests.into_iter().enumerate() {
            buf.iter_mut().for_each(|b| *b = 0);
            let set = |buf: &mut Vec<u8>, h: Vec<u8>| {
                for (d, s) in buf.iter_mut().zip(h) {
                    *d = s;
                }
            };
            let mut hd = (0u8, ct, it, 0u16, cl, ce, 4u16, 4u16, depth, 0u8);
            let hdr = |h: &(u8, u8, u8, u16, u16, u8, u16, u16, u8, u8)| {
                tga(h.0, h.1, h.2, h.3, h.4, h.5, h.6, h.7, h.8, h.9)
            };
            set(&mut buf, hdr(&hd));
            let size = 18 + extra;
            check(&mut ctx, &buf, size, want, i, "plain");
            // X/Y origin ignored.
            for (d, v) in buf.iter_mut().skip(8).zip([5, 0, 5, 0]) {
                *d = v;
            }
            check(&mut ctx, &buf, size, want, i, "origin");
            if let Some(d) = buf.get_mut(17) {
                *d = 0xcf;
            }
            check(&mut ctx, &buf, size, want, i, "descriptor");
            if want.is_none() {
                continue;
            }
            // A footer after the header: not validated.
            check(&mut ctx, &buf, size + 26, want, i, "footer");
            hd.2 |= 8;
            hd.9 = 0xcf;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size, want, i, "rle");
            hd.2 &= !8;
            set(&mut buf, hdr(&hd));
            if it == cm {
                continue;
            }
            // The colour map fields count in the header size even without a map.
            hd.4 = 1;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size, want, i, "map length 1");
            hd.5 = 8;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size, None, i, "entry 8");
            check(&mut ctx, &buf, size + 1, want, i, "entry 8 + 1");
            hd.0 = 1;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size + 1, None, i, "id 1");
            check(&mut ctx, &buf, size + 2, want, i, "id 1 + 2");
            // A colour map type with no map, or an entry size not 15/16/24/32.
            (hd.0, hd.5, hd.4, hd.1) = (0, 0, 0, 1);
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size + 2, None, i, "empty map");
            (hd.5, hd.4) = (8, 1);
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size + 1, None, i, "map entry 8");
            hd.5 = 16;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size + 2, want, i, "map entry 16");
            hd.3 = 512;
            set(&mut buf, hdr(&hd));
            check(&mut ctx, &buf, size + 2, want, i, "first entry");
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXGetImageInfo (lines 706-1140) (LGPL-2.1-or-later)
/// test_D3DXGetImageInfo: the arguments and each embedded image's D3DXIMAGE_INFO.
#[test]
fn get_image_info() {
    in_own_process(concat!(module_path!(), "::get_image_info"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        put(c, BMP_1BPP);
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, BMP_1BPP.len() as u32, INFO),
            S_OK
        );
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, BMP_1BPP.len() as u32 + 5, INFO),
            S_OK
        );
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, BMP_1BPP.len() as u32, 0),
            S_OK
        );
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(
                c,
                FILE.wrapping_add(1),
                BMP_1BPP.len() as u32 - 1,
                INFO
            ),
            D3DXERR_INVALIDDATA
        );
        for (data, size, out) in [
            (FILE, 0, INFO),
            (FILE, 0, 0),
            (0, 0, INFO),
            (0, 4, 0),
            (0, 4, INFO),
            (0, 0, 0),
        ] {
            assert_eq!(
                D3DXGetImageInfoFromFileInMemory(c, data, size, out),
                D3DERR_INVALIDCALL
            );
        }
        put(c, NOIMAGE);
        assert_eq!(D3DXGetImageInfoFromFileInMemory(c, FILE, 4, 0), S_OK);
        assert_eq!(
            D3DXGetImageInfoFromFileInMemory(c, FILE, 4, INFO),
            D3DXERR_INVALIDDATA
        );

        // (image, info: width, height, depth, mips, format, type, file format).
        #[rustfmt::skip]
        let images: [(&[u8], [u32; 7]); 16] = [
            (BMP_1BPP, [1, 1, 1, 1, D3DFMT_P8, 3, 0]),
            (BMP_4BPP, [1, 1, 1, 1, D3DFMT_P8, 3, 0]),
            (BMP_8BPP, [1, 1, 1, 1, D3DFMT_P8, 3, 0]),
            (BMP_32BPP_XRGB, [2, 2, 1, 1, D3DFMT_X8R8G8B8, 3, 0]),
            (BMP_32BPP_ARGB, [2, 2, 1, 1, D3DFMT_A8R8G8B8, 3, 0]),
            (JPG_RGB_2_2, [2, 2, 1, 1, D3DFMT_X8R8G8B8, 3, 1]),
            (JPG_GRAYSCALE_2_2, [2, 2, 1, 1, D3DFMT_L8, 3, 1]),
            (PNG_2_2_48BPP_RGB, [2, 2, 1, 1, D3DFMT_A16B16G16R16, 3, 3]),
            (PNG_2_2_64BPP_RGBA, [2, 2, 1, 1, D3DFMT_A16B16G16R16, 3, 3]),
            (PNG_2_2_24BPP_BGR, [2, 2, 1, 1, D3DFMT_X8R8G8B8, 3, 3]),
            (PNG_GRAYSCALE, [1, 1, 1, 1, D3DFMT_L8, 3, 3]),
            (DDS_24BIT, [2, 2, 1, 2, D3DFMT_R8G8B8, 3, 4]),
            (DDS_16BIT, [2, 2, 1, 1, D3DFMT_X1R5G5B5, 3, 4]),
            (DDS_8BIT, [16, 4, 1, 1, D3DFMT_P8, 3, 4]),
            (DDS_CUBE_MAP, [4, 4, 1, 1, cc(b"DXT5"), 5, 4]),
            (DDS_VOLUME_MAP, [4, 4, 2, 3, cc(b"DXT3"), 4, 4]),
        ];
        for (i, (img, want)) in images.iter().enumerate() {
            let got = info_all(c, img);
            // Only the fields Wine checks for the BMPs and the grey PNG.
            match i {
                0..=4 | 10 => assert_eq!(
                    got.map(|g| (g[2], g[4])),
                    Ok((want[2], want[4])),
                    "image {i}"
                ),
                _ => assert_eq!(got, Ok(*want), "image {i}"),
            }
        }
        assert_eq!(info_all(c, BMP_2BPP), Err(D3DXERR_INVALIDDATA));
        assert_eq!(
            info(c, DDS_16BIT, DDS_16BIT.len() - 1),
            Err(D3DXERR_INVALIDDATA)
        );
        // As Wine (a todo_wine against native): a BMP short of its pixels still has info.
        assert!(info(c, BMP_1BPP, BMP_1BPP.len() - 1).is_ok());
    });
}

fn surface(id: u32, w: u32, h: u32, format: u32) -> u32 {
    d3d9::lock()
        .objects
        .insert(id, d3d9::surface(w, h, format, 0, 3, 0));
    id
}

fn pixels(ctx: &mut Context, surf: u32, bpp: usize, w: u32, h: u32) -> Vec<u8> {
    assert_eq!(
        IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, 0x10),
        S_OK
    );
    let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
    let out = (0..h)
        .flat_map(|y| {
            crate::guest::bytes(
                &ctx.memory,
                bits.wrapping_add(y.wrapping_mul(pitch)),
                bpp * w as usize,
            )
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
        })
        .collect();
    IDirect3DSurface9::UnlockRect(ctx, surf);
    out
}

fn words(b: &[u8]) -> Vec<u32> {
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn load_file(
    ctx: &mut Context,
    surf: u32,
    data: &[u8],
    len: usize,
    rect: Option<[i32; 4]>,
    filter: u32,
    info: bool,
) -> u32 {
    put(ctx, data);
    let r = match rect {
        Some(r) => {
            ctx.memory.write(RECT, r);
            RECT
        }
        None => 0,
    };
    D3DXLoadSurfaceFromFileInMemory(
        ctx,
        surf,
        0,
        0,
        FILE,
        len as u32,
        r,
        filter,
        0,
        if info { INFO } else { 0 },
    )
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_D3DXLoadSurface D3DXLoadSurfaceFromFileInMemory part (lines 2495-3860) (LGPL-2.1-or-later)
/// test_D3DXLoadSurface's D3DXLoadSurfaceFromFileInMemory checks: the arguments, BMP, indexed
/// DDS and PNG pixels, 16-bit PNGs.
#[test]
fn load_surface_from_file() {
    in_own_process(concat!(module_path!(), "::load_surface_from_file"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let s = surface(0x9000_0001, 4, 4, D3DFMT_A8R8G8B8);
        let n = BMP_1BPP.len();
        assert_eq!(
            load_file(c, s, BMP_1BPP, n, None, D3DX_DEFAULT, false),
            S_OK
        );
        assert_eq!(
            load_file(c, s, NOIMAGE, 4, None, D3DX_DEFAULT, false),
            D3DXERR_INVALIDDATA
        );
        assert_eq!(
            load_file(c, s, BMP_1BPP, 0, None, D3DX_DEFAULT, false),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXLoadSurfaceFromFileInMemory(c, 0, 0, 0, FILE, n as u32, 0, D3DX_DEFAULT, 0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXLoadSurfaceFromFileInMemory(c, s, 0, 0, 0, 8, 0, D3DX_DEFAULT, 0, 0),
            D3DERR_INVALIDCALL
        );

        // An index BMP: alpha isn't taken from its palette.
        assert_eq!(load_file(c, s, BMP_1BPP, n, None, 1, false), S_OK);
        assert_eq!(words(&pixels(c, s, 4, 1, 1)), [0xfff3f2f1]);

        // Indexed DDS files, 2x2 of them.
        let rect = Some([0, 0, 2, 2]);
        assert_eq!(
            load_file(c, s, DDS_8BIT, DDS_8BIT.len(), rect, 1, false),
            S_OK
        );
        let p = words(&pixels(c, s, 4, 4, 2));
        assert_eq!([p[0], p[1], p[4], p[5]], [0xffec2700; 4]);
        assert_eq!(
            load_file(c, s, DDS_A8P8, DDS_A8P8.len(), rect, 1, false),
            S_OK
        );
        let p = words(&pixels(c, s, 4, 4, 2));
        assert_eq!(
            [p[0], p[1], p[4], p[5]],
            [0xf0000000, 0xe0004000, 0xb0400000, 0xa0404000]
        );

        // 16-bit PNGs into A16B16G16R16.
        let s16 = surface(0x9000_0002, 2, 2, D3DFMT_A16B16G16R16);
        let q = |b: &[u8]| -> Vec<u64> {
            b.chunks_exact(8)
                .map(|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8])))
                .collect()
        };
        assert_eq!(
            load_file(
                c,
                s16,
                PNG_2_2_48BPP_RGB,
                PNG_2_2_48BPP_RGB.len(),
                None,
                1,
                false
            ),
            S_OK
        );
        assert_eq!(
            q(&pixels(c, s16, 8, 2, 2)),
            [
                0xffff202010100000,
                0xffff505040403030,
                0xffff808070706060,
                0xffffb0b0a0a09090
            ]
        );
        assert_eq!(
            load_file(
                c,
                s16,
                PNG_2_2_64BPP_RGBA,
                PNG_2_2_64BPP_RGBA.len(),
                None,
                1,
                false
            ),
            S_OK
        );
        assert_eq!(
            q(&pixels(c, s16, 8, 2, 2)),
            [
                0x3030202010100000,
                0x7070606050504040,
                0xb0b0a0a090908080,
                0xf0f0e0e0d0d0c0c0
            ]
        );

        // Indexed PNGs (1, 2 and 4 bpp) into A8R8G8B8, with their info.
        let s2 = surface(0x9000_0003, 2, 2, D3DFMT_A8R8G8B8);
        for (png, want) in [
            (
                PNG_2_2_1BPP_INDEXED,
                [0xffffffff, 0x00000000, 0x00000000, 0xffffffff],
            ),
            (
                PNG_2_2_2BPP_INDEXED,
                [0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff],
            ),
            (
                PNG_2_2_4BPP_INDEXED,
                [0xf0000000, 0xf0444444, 0xf0888888, 0xf0cccccc],
            ),
        ] {
            assert_eq!(load_file(c, s2, png, png.len(), rect, 1, true), S_OK);
            assert_eq!(
                c.memory.read::<[u32; 7]>(INFO),
                [2, 2, 1, 1, D3DFMT_P8, 3, 3]
            );
            assert_eq!(words(&pixels(c, s2, 4, 2, 2)), want);
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/surface.c test_load_surface_from_tga (lines 1842-2290) (LGPL-2.1-or-later)
/// test_load_surface_from_tga: colour-mapped, true colour and grey TGAs, plain and RLE, in all
/// four orientations; a byte short fails; RLE packets can't cross rows.
#[test]
fn load_surface_from_tga() {
    in_own_process(concat!(module_path!(), "::load_surface_from_tga"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let (cm, tc, gs, rle) = (1u8, 2u8, 3u8, 8u8);
        #[rustfmt::skip]
        let tests: [(u8, u8, u16, u8, u8, &[u8], &[u8], &[u8]); 16] = [
            (1, cm, 256, 15, 8, TEST_TGA_COLOR_MAP_15BPP, TEST_TGA_COLOR_MAP_INDEX_4_4, TEST_TGA_COLOR_MAP_15BPP_EXPECTED),
            (1, cm | rle, 256, 15, 8, TEST_TGA_COLOR_MAP_15BPP, TEST_TGA_COLOR_MAP_INDEX_4_4_RLE, TEST_TGA_COLOR_MAP_15BPP_RLE_EXPECTED),
            (1, cm, 256, 16, 8, TEST_TGA_COLOR_MAP_16BPP, TEST_TGA_COLOR_MAP_INDEX_4_4, TEST_TGA_COLOR_MAP_16BPP_EXPECTED),
            (1, cm, 256, 24, 8, TEST_TGA_COLOR_MAP_24BPP, TEST_TGA_COLOR_MAP_INDEX_4_4, TEST_TGA_COLOR_MAP_24BPP_EXPECTED),
            (1, cm, 256, 32, 8, TEST_TGA_COLOR_MAP_32BPP, TEST_TGA_COLOR_MAP_INDEX_4_4, TEST_TGA_COLOR_MAP_32BPP_EXPECTED),
            (1, cm, 128, 32, 8, &TEST_TGA_COLOR_MAP_32BPP[..512], TEST_TGA_COLOR_MAP_INDEX_4_4, TEST_TGA_COLOR_MAP_HALF_32BPP_EXPECTED),
            (0, tc, 0, 0, 15, &[], TEST_TGA_TRUE_COLOR_15BPP_4_4, TEST_TGA_TRUE_COLOR_15BPP_4_4),
            (0, tc | rle, 0, 0, 15, &[], TEST_TGA_TRUE_COLOR_15BPP_4_4_RLE, TEST_TGA_TRUE_COLOR_15BPP_RLE_EXPECTED),
            (0, tc, 0, 0, 16, &[], TEST_TGA_TRUE_COLOR_16BPP_4_4, TEST_TGA_TRUE_COLOR_16BPP_4_4),
            (0, tc | rle, 0, 0, 16, &[], TEST_TGA_TRUE_COLOR_16BPP_4_4_RLE, TEST_TGA_TRUE_COLOR_16BPP_RLE_EXPECTED),
            (0, tc, 0, 0, 24, &[], TEST_TGA_TRUE_COLOR_24BPP_4_4, TEST_TGA_TRUE_COLOR_24BPP_4_4),
            (0, tc | rle, 0, 0, 24, &[], TEST_TGA_TRUE_COLOR_24BPP_4_4_RLE, TEST_TGA_TRUE_COLOR_24BPP_RLE_EXPECTED),
            (0, tc, 0, 0, 32, &[], TEST_TGA_TRUE_COLOR_32BPP_4_4, TEST_TGA_TRUE_COLOR_32BPP_4_4),
            (0, tc | rle, 0, 0, 32, &[], TEST_TGA_TRUE_COLOR_32BPP_4_4_RLE, TEST_TGA_TRUE_COLOR_32BPP_RLE_EXPECTED),
            (0, gs, 0, 0, 8, &[], TEST_TGA_GRAYSCALE_8BPP_4_4, TEST_TGA_GRAYSCALE_8BPP_4_4),
            (0, gs | rle, 0, 0, 8, &[], TEST_TGA_GRAYSCALE_8BPP_4_4_RLE, TEST_TGA_GRAYSCALE_8BPP_RLE_EXPECTED),
        ];
        for (i, (ct, it, cl, ce, depth, map, px, want)) in tests.into_iter().enumerate() {
            let build = |desc: u8| {
                let mut f = tga(0, ct, it, 0, cl, ce, 4, 4, depth, desc);
                f.extend_from_slice(map);
                f.extend_from_slice(px);
                f
            };
            let file = build(0);
            let inf = info_all(c, &file).unwrap_or_default();
            let fmt = if inf[4] == D3DFMT_P8 {
                D3DFMT_A8B8G8R8
            } else {
                inf[4]
            };
            let bpp = match fmt {
                D3DFMT_X1R5G5B5 | D3DFMT_A1R5G5B5 => 2,
                D3DFMT_R8G8B8 => 3,
                D3DFMT_L8 => 1,
                _ => 4,
            };
            let s = surface(0x9000_0100 + i as u32, 4, 4, fmt);
            assert!(info(c, &file, file.len() - 1).is_ok(), "test {i}");
            assert_eq!(
                load_file(c, s, &file, file.len() - 1, None, 1, false),
                D3DXERR_INVALIDDATA,
                "test {i}"
            );
            for (desc, rtl, btt) in [
                (0u8, false, true),
                (0x20, false, false),
                (0x10, true, true),
                (0x30, true, false),
            ] {
                let f = build(desc);
                assert_eq!(
                    load_file(c, s, &f, f.len(), None, 1, false),
                    S_OK,
                    "test {i} {desc:#x}"
                );
                let got = pixels(c, s, bpp, 4, 4);
                for y in 0..4usize {
                    for x in 0..4usize {
                        let ey = if btt { 3 - y } else { y };
                        let ex = if rtl { 3 - x } else { x };
                        let g = got.get((y * 4 + x) * bpp..(y * 4 + x + 1) * bpp);
                        let e = want.get((ey * 4 + ex) * bpp..(ey * 4 + ex + 1) * bpp);
                        assert_eq!(g, e, "test {i} desc {desc:#x} ({x},{y})");
                    }
                }
            }
        }
        // RLE packets cannot cross row boundaries (4x2, top to bottom).
        for (i, bits) in [15u8, 16, 24, 32].into_iter().enumerate() {
            let packet = usize::from(bits).div_ceil(8) + 1;
            let mut f = tga(0, 0, tc | rle, 0, 0, 0, 4, 2, bits, 0x20);
            let fmt = info_all(c, &f).unwrap_or_default()[4];
            let s = surface(0x9000_0200 + i as u32, 4, 2, fmt);
            f.resize(18 + 2 * packet, 0);
            f[18] = 0x87;
            assert_eq!(
                load_file(c, s, &f, 18 + packet, None, 1, false),
                D3DXERR_INVALIDDATA,
                "{bits}"
            );
            f[18] = 0x83;
            f[18 + packet] = 0x83;
            assert_eq!(load_file(c, s, &f, f.len(), None, 1, false), S_OK, "{bits}");
            f[18 + packet] = 0x82;
            assert_eq!(
                load_file(c, s, &f, f.len(), None, 1, false),
                D3DXERR_INVALIDDATA,
                "{bits}"
            );
        }
    });
}

// provenance: wine-data dlls/d3dx9_36/tests/d3dx9_test_images.h (jpg images); expected D3DXIMAGE_INFO as in tests/surface.c (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// JPEG pixels: a grey 2x2 into L8 and a colour one into X8R8G8B8 decode to Wine's format;
/// the colours are zune-jpeg's (see image.rs), checked for size and opaque alpha only.
#[test]
fn load_surface_from_jpeg() {
    in_own_process(concat!(module_path!(), "::load_surface_from_jpeg"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        let s = surface(0x9000_0001, 2, 2, D3DFMT_A8R8G8B8);
        assert_eq!(
            load_file(c, s, JPG_RGB_2_2, JPG_RGB_2_2.len(), None, 1, true),
            S_OK
        );
        assert_eq!(
            c.memory.read::<[u32; 7]>(INFO),
            [2, 2, 1, 1, D3DFMT_X8R8G8B8, 3, 1]
        );
        assert!(
            words(&pixels(c, s, 4, 2, 2))
                .iter()
                .all(|p| p >> 24 == 0xff)
        );
        assert_eq!(
            load_file(
                c,
                s,
                JPG_GRAYSCALE_2_2,
                JPG_GRAYSCALE_2_2.len(),
                None,
                1,
                true
            ),
            S_OK
        );
        assert_eq!(
            c.memory.read::<[u32; 7]>(INFO),
            [2, 2, 1, 1, D3DFMT_L8, 3, 1]
        );
        // Grey: r = g = b.
        for p in words(&pixels(c, s, 4, 2, 2)) {
            assert_eq!((p >> 16) & 0xff, p & 0xff);
            assert_eq!((p >> 8) & 0xff, p & 0xff);
        }
    });
}
