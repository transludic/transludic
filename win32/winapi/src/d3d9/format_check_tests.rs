//! CheckDeviceFormat: Wine's checks and the games' probes.

use super::format::fmt::*;
use super::usage_bits::*;
use super::*;

const SURFACE: u32 = 1;
const TEXTURE: u32 = 3;
const VOLUMETEXTURE: u32 = 4;
const CUBE: u32 = 5;
const VB: u32 = 6;

fn check(usage: u32, rtype: u32, format: u32) -> u32 {
    check_format(0, X8R8G8B8, usage, rtype, format, true)
}

// provenance: wine-informed dlls/d3d9/tests/device.c test_check_device_format (the expected answers; the code is ours)
/// Wine's d3d9 tests (dlls/d3d9/tests/device.c test_format_unknown / test_check_device_format).
#[test]
fn wine_conformance() {
    // An unknown adapter format is an invalid call; a non-display one isn't available.
    assert_eq!(
        check_format(0, 0, 0, SURFACE, A8R8G8B8, true),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        check_format(0, A8R8G8B8, 0, TEXTURE, X8R8G8B8, true),
        D3DERR_NOTAVAILABLE
    );
    assert_eq!(check(0, TEXTURE, X8R8G8B8), S_OK);
    assert_eq!(
        check_format(1, X8R8G8B8, 0, TEXTURE, X8R8G8B8, true),
        D3DERR_INVALIDCALL
    );
    // SRGBWRITE on a plain surface isn't allowed (without RENDERTARGET).
    assert_eq!(
        check(QUERY_SRGBWRITE, SURFACE, A8R8G8B8),
        D3DERR_NOTAVAILABLE
    );
    // An unknown resource type.
    assert_eq!(check(0, 99, A8R8G8B8), D3DERR_INVALIDCALL);
    // Buffers: Windows returns D3DERR_INVALIDCALL for VERTEXBUFFER/INDEXBUFFER
    // (Wine: dlls/d3d9/tests/device.c test_check_device_format).
    assert_eq!(check(0, VB, 100), D3DERR_INVALIDCALL);
    assert_eq!(check(SOFTWAREPROCESSING, VB, 100), D3DERR_INVALIDCALL);
}

/// Usage is honoured: render targets, depth buffers, filtering, blending, vertex textures,
/// sRGB and bump maps as our backends do them.
#[test]
fn usage_and_type() {
    // The probes the games make (their logged CheckDeviceFormat lines, native WebGPU runs
    // of halo_prog and hbm_prog, 2026-12-07): all must stay yes.
    // Halo Trial: an A8R8G8B8 render target surface.
    assert_eq!(check(RENDERTARGET, SURFACE, A8R8G8B8), S_OK);
    // Blood Money: textures of these formats, R16F/R32F render target textures, a D24S8
    // depth surface.
    for f in [
        A8R8G8B8,
        A1R5G5B5,
        A4R4G4B4,
        P8,
        X8L8V8U8,
        D3DFMT_DXT1,
        DXT2,
        D3DFMT_DXT3,
        DXT4,
        D3DFMT_DXT5,
    ] {
        assert_eq!(check(0, TEXTURE, f), S_OK, "{f:#x}");
    }
    for f in [R16F, R32F] {
        assert_eq!(check(RENDERTARGET, TEXTURE, f), S_OK, "{f:#x}");
    }
    assert_eq!(check(DEPTHSTENCIL, SURFACE, D24S8), S_OK);
    // Other common ones.
    for f in [A8R8G8B8, X8R8G8B8, R5G6B5, A16B16G16R16F] {
        assert_eq!(check(RENDERTARGET, TEXTURE, f), S_OK, "{f}");
        assert_eq!(check(RENDERTARGET, SURFACE, f), S_OK, "{f}");
        assert_eq!(
            check(QUERY_POSTPIXELSHADER_BLENDING, TEXTURE, f),
            S_OK,
            "{f}"
        );
        assert_eq!(check(QUERY_FILTER, TEXTURE, f), S_OK, "{f}");
    }
    for f in [
        D3DFMT_DXT1,
        D3DFMT_DXT3,
        D3DFMT_DXT5,
        A8,
        L8,
        A8L8,
        V8U8,
        P8,
    ] {
        assert_eq!(check(0, TEXTURE, f), S_OK, "{f}");
        assert_eq!(check(0, CUBE, f), S_OK, "{f}");
        assert_eq!(check(RENDERTARGET, TEXTURE, f), D3DERR_NOTAVAILABLE, "{f}");
    }
    for f in [D24S8, D24X8, D16, D32] {
        assert_eq!(check(DEPTHSTENCIL, SURFACE, f), S_OK, "{f}");
        // Not sampled as Direct3D samples them (hardware shadow maps), and not plain surfaces.
        assert_eq!(check(0, SURFACE, f), D3DERR_NOTAVAILABLE, "{f}");
        assert_eq!(check(DEPTHSTENCIL, TEXTURE, f), D3DERR_NOTAVAILABLE, "{f}");
        assert_eq!(check(0, TEXTURE, f), D3DERR_NOTAVAILABLE, "{f}");
        assert_eq!(check(RENDERTARGET, SURFACE, f), D3DERR_NOTAVAILABLE, "{f}");
    }
    assert_eq!(check(DEPTHSTENCIL, SURFACE, A8R8G8B8), D3DERR_NOTAVAILABLE);
    // 32-bit floats: render targets, no blending or filtering.
    assert_eq!(check(RENDERTARGET, TEXTURE, R32F), S_OK);
    assert_eq!(
        check(RENDERTARGET | QUERY_POSTPIXELSHADER_BLENDING, TEXTURE, R32F),
        D3DERR_NOTAVAILABLE
    );
    assert_eq!(
        check(QUERY_FILTER, TEXTURE, A32B32G32R32F),
        D3DERR_NOTAVAILABLE
    );
    // 16-bit unsigned formats are stored as 8 bits: textures, not targets.
    assert_eq!(check(0, TEXTURE, G16R16), S_OK);
    assert_eq!(check(RENDERTARGET, TEXTURE, G16R16), D3DERR_NOTAVAILABLE);
    // sRGB isn't implemented.
    assert_eq!(
        check(QUERY_SRGBREAD, TEXTURE, A8R8G8B8),
        D3DERR_NOTAVAILABLE
    );
    assert_eq!(
        check(RENDERTARGET | QUERY_SRGBWRITE, SURFACE, A8R8G8B8),
        D3DERR_NOTAVAILABLE
    );
    // Vertex textures: the WebGPU backend's only.
    assert_eq!(check(QUERY_VERTEXTEXTURE, TEXTURE, R32F), S_OK);
    assert_eq!(
        check_format(0, X8R8G8B8, QUERY_VERTEXTEXTURE, TEXTURE, R32F, false),
        D3DERR_NOTAVAILABLE
    );
    // Bump maps, not on cubes.
    assert_eq!(check(QUERY_LEGACYBUMPMAP, TEXTURE, V8U8), S_OK);
    assert_eq!(
        check(QUERY_LEGACYBUMPMAP, TEXTURE, A8R8G8B8),
        D3DERR_NOTAVAILABLE
    );
    assert_eq!(check(QUERY_LEGACYBUMPMAP, CUBE, V8U8), D3DERR_NOTAVAILABLE);
    // Volumes: no targets.
    assert_eq!(check(0, VOLUMETEXTURE, A8R8G8B8), S_OK);
    assert_eq!(
        check(RENDERTARGET, VOLUMETEXTURE, A8R8G8B8),
        D3DERR_NOTAVAILABLE
    );
    // Mipmaps are generated for render target formats that filter, not for others.
    assert_eq!(check(AUTOGENMIPMAP, TEXTURE, A8R8G8B8), S_OK);
    assert_eq!(check(AUTOGENMIPMAP, TEXTURE, DXT1), D3DOK_NOAUTOGEN);
    assert_eq!(
        check(RENDERTARGET | AUTOGENMIPMAP, TEXTURE, L8),
        D3DERR_NOTAVAILABLE
    );
    // Vendor formats stay refused.
    assert_eq!(check(DEPTHSTENCIL, TEXTURE, INTZ), D3DERR_NOTAVAILABLE);
    assert_eq!(check(RENDERTARGET, SURFACE, NULL), D3DERR_NOTAVAILABLE);
}
