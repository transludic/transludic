// SPDX-License-Identifier: Apache-2.0
// fvf_to_declaration carries Wine's fvf_to_decl_tests rows; the rest is this project's. See NOTICE
// and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3d9/tests/device.c:
//   Copyright (C) 2006 Ivan Gyurdiev
//   Copyright (C) 2006 Vitaliy Margolen
//   Copyright (C) 2006 Chris Robinson
//   Copyright 2006-2008, 2010-2011, 2013 Stefan Dösinger for CodeWeavers
//   Copyright 2005, 2006, 2007 Henri Verbeet
//   Copyright 2013-2014 Henri Verbeet for CodeWeavers
//   Copyright (C) 2008 Rico Schüller
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! D3D9 Reset, mode changes and surface sizes with degenerate values: a 0x0 back buffer (the
//! window's size), 1x1, odd sizes, DXTn sizes that aren't whole blocks, and sizes whose bytes
//! don't fit in 32 bits (D3DERR_INVALIDCALL, not a size that wrapped).

use super::*;
use crate::test_util::{context, in_own_process};

/// Byte sizes of images of every small and odd size: at least one block, pitch x rows.
#[test]
fn image_size_small_and_odd() {
    for (format, w, h, pitch, size) in [
        (D3DFMT_X8R8G8B8, 0, 0, 4, 4),
        (D3DFMT_X8R8G8B8, 1, 1, 4, 4),
        (D3DFMT_X8R8G8B8, 641, 479, 2564, 2564 * 479),
        (D3DFMT_DXT1, 0, 0, 8, 8),
        (D3DFMT_DXT1, 1, 1, 8, 8),
        (D3DFMT_DXT1, 5, 3, 16, 16),
        (D3DFMT_DXT1, 641, 479, 161 * 8, 161 * 8 * 120),
    ] {
        assert_eq!(
            image_size(format, w, h),
            (pitch, size),
            "{format:#x} {w}x{h}"
        );
        assert!(image_fits(format, w, h, 1));
    }
}

/// Sizes whose bytes overflow 32 bits don't fit; the largest the caps allow (8192) do.
#[test]
fn image_fits_limits() {
    assert!(image_fits(D3DFMT_A8R8G8B8, 8192, 8192, 1));
    for (format, w, h, d) in [
        (D3DFMT_A8R8G8B8, 1 << 16, 1 << 16, 1),
        (D3DFMT_A8R8G8B8, u32::MAX, 1, 1),
        (D3DFMT_A8R8G8B8, 1, u32::MAX, 2),
        (D3DFMT_A8R8G8B8, 2048, 2048, 2048),
        (D3DFMT_DXT1, u32::MAX, 4, 1),
    ] {
        assert!(!image_fits(format, w, h, d), "{w}x{h}x{d}");
    }
}

/// CreateTexture and the other surface makers answer D3DERR_INVALIDCALL for a size beyond
/// memory, before making anything.
#[test]
fn create_surfaces_beyond_memory() {
    let mut ctx = context();
    let out = 0x2000;
    let huge = 1 << 20;
    assert_eq!(
        IDirect3DDevice9::CreateTexture(&mut ctx, 0, huge, huge, 1, 0, D3DFMT_A8R8G8B8, 0, out, 0),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::CreateCubeTexture(&mut ctx, 0, huge, 1, 0, D3DFMT_A8R8G8B8, 0, out, 0),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::CreateVolumeTexture(
            &mut ctx,
            0,
            4096,
            4096,
            4096,
            1,
            0,
            D3DFMT_A8R8G8B8,
            0,
            out,
            0
        ),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::CreateRenderTarget(
            &mut ctx,
            0,
            huge,
            huge,
            D3DFMT_A8R8G8B8,
            0,
            0,
            0,
            out,
            0
        ),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::CreateDepthStencilSurface(
            &mut ctx,
            0,
            huge,
            huge,
            D3DFMT_D24S8,
            0,
            0,
            0,
            out,
            0
        ),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::CreateOffscreenPlainSurface(
            &mut ctx,
            0,
            huge,
            huge,
            D3DFMT_A8R8G8B8,
            0,
            out,
            0
        ),
        D3DERR_INVALIDCALL
    );
}

/// Reset to 0x0 (the window's size: 1280x720 here), 1x1, odd sizes and back: the back buffer
/// and the automatic depth buffer take each size, their byte size is the image's; a size beyond
/// memory is D3DERR_INVALIDCALL with the device as it was.
#[test]
fn reset_degenerate_sizes() {
    in_own_process(concat!(module_path!(), "::reset_degenerate_sizes"), || {
        let mut ctx = context();
        let (bb, ds) = (0x9000_0001, 0x9000_0002);
        {
            let mut st = lock();
            st.objects.insert(
                bb,
                surface(
                    640,
                    480,
                    D3DFMT_X8R8G8B8,
                    D3DUSAGE_RENDERTARGET,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            );
            st.objects.insert(
                ds,
                surface(
                    640,
                    480,
                    D3DFMT_D24S8,
                    D3DUSAGE_DEPTHSTENCIL,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            );
            st.backbuffer = bb;
            st.auto_depth = ds;
        }
        let pp_at = 0x3000;
        for (w, h, want) in [
            (0, 0, Some((1280, 720))),
            (1, 1, Some((1, 1))),
            (0, 480, Some((1280, 720))),
            (641, 479, Some((641, 479))),
            (1 << 20, 1 << 20, None),
            (8192, 8192, Some((8192, 8192))),
        ] {
            let mut pp = [0u32; 14];
            (pp[0], pp[1], pp[2]) = (w, h, D3DFMT_UNKNOWN);
            (pp[9], pp[10]) = (1, D3DFMT_D24S8);
            ctx.memory.write(pp_at, pp);
            let before = lock().present_params;
            let hr = IDirect3DDevice9::Reset(&mut ctx, 0, pp_at);
            let st = lock();
            match want {
                None => {
                    assert_eq!(hr, D3DERR_INVALIDCALL, "Reset to {w}x{h}");
                    assert_eq!(
                        st.present_params, before,
                        "Reset to {w}x{h} changed the device"
                    );
                }
                Some((ew, eh)) => {
                    assert_eq!(hr, S_OK, "Reset to {w}x{h}");
                    assert_eq!((st.present_params[0], st.present_params[1]), (ew, eh));
                    for (o, format) in [(bb, D3DFMT_X8R8G8B8), (ds, D3DFMT_D24S8)] {
                        let o = &st.objects[&o];
                        assert_eq!((o.width, o.height), (ew, eh));
                        assert_eq!(o.size, image_size(format, ew, eh).1);
                    }
                }
            }
        }
    });
}

/// EnumAdapterModes gives the modes GetAdapterModeCount counts, for that format, and nothing
/// past them: D3DERR_INVALIDCALL for an index at or past the count and for a format without
/// modes, with the caller's D3DDISPLAYMODE untouched (never a zeroed mode that reads as 0x0 at
/// 0 Hz: Halo lists one).
#[test]
fn enum_adapter_modes_in_range_only() {
    let mut ctx = context();
    let at = 0x2000;
    for format in [
        D3DFMT_X8R8G8B8,
        D3DFMT_R5G6B5,
        D3DFMT_A8R8G8B8,
        D3DFMT_UNKNOWN,
    ] {
        let count = IDirect3D9::GetAdapterModeCount(&mut ctx, 0, 0, format);
        for mode in 0..count {
            ctx.memory.write::<[u32; 4]>(at, [0; 4]);
            assert_eq!(
                IDirect3D9::EnumAdapterModes(&mut ctx, 0, 0, format, mode, at),
                S_OK
            );
            let [w, h, hz, f] = ctx.memory.read::<[u32; 4]>(at);
            assert!(
                w >= 640 && h >= 480 && hz > 0,
                "{format:#x} mode {mode}: {w}x{h} {hz} Hz"
            );
            assert_eq!(f, format);
        }
        for mode in [count, count + 1, u32::MAX] {
            let marker = [0xdead_beef_u32; 4];
            ctx.memory.write(at, marker);
            assert_eq!(
                IDirect3D9::EnumAdapterModes(&mut ctx, 0, 0, format, mode, at),
                D3DERR_INVALIDCALL,
                "{format:#x} mode {mode} of {count}"
            );
            assert_eq!(ctx.memory.read::<[u32; 4]>(at), marker);
        }
    }
    // Another adapter has no modes.
    assert_eq!(
        IDirect3D9::GetAdapterModeCount(&mut ctx, 0, 1, D3DFMT_X8R8G8B8),
        0
    );
    assert_eq!(
        IDirect3D9::EnumAdapterModes(&mut ctx, 0, 1, D3DFMT_X8R8G8B8, 0, at),
        D3DERR_INVALIDCALL
    );
}

/// A windowed Reset to a 0 width or height takes the window's (640x480 with no window), each
/// side on its own, as Windows and Wine do; full screen keeps 1280x720.
#[test]
fn reset_windowed_zero_takes_window_size() {
    in_own_process(
        concat!(module_path!(), "::reset_windowed_zero_takes_window_size"),
        || {
            for (w, h, windowed, want) in [
                (0, 0, 1, (640, 480)),
                (0, 600, 1, (640, 600)),
                (800, 0, 1, (800, 480)),
                (1024, 768, 1, (1024, 768)),
                (0, 0, 0, (1280, 720)),
                (0, 480, 0, (1280, 720)),
            ] {
                let mut pp = [0u32; 14];
                (pp[0], pp[1], pp[8]) = (w, h, windowed);
                default_size(&mut pp);
                assert_eq!((pp[0], pp[1]), want, "{w}x{h} windowed {windowed}");
            }
        },
    );
}

/// The display mode Direct3D reports is the desktop window's size, and that leaves smaller
/// modes for a windowed game to pick (Halo keeps only modes smaller than the desktop).
#[test]
fn desktop_mode_is_desktop_window() {
    let mut ctx = context();
    let at = 0x2000;
    assert_eq!(IDirect3D9::GetAdapterDisplayMode(&mut ctx, 0, 0, at), S_OK);
    let [w, h, _, _] = ctx.memory.read::<[u32; 4]>(at);
    assert_eq!((w, h), crate::user32::DESKTOP_SIZE);
    assert!(MODES.iter().filter(|&&(mw, mh)| mw < w && mh < h).count() >= 4);
}

/// RasterCaps WFOG and ZFOG on GL, whose table fog goes by w under a perspective projection, as
/// Wine reports (dlls/wined3d/directx.c wined3d_get_device_caps); ZFOG only on WebGPU, whose
/// table fog goes by the window z (raster_caps). The device's caps are GL's here.
#[test]
fn raster_caps_wfog_on_gl_only() {
    const ZFOG: u32 = 0x0020_0000;
    assert_eq!(
        raster_caps(false) & (RASTERCAPS_WFOG | ZFOG),
        RASTERCAPS_WFOG | ZFOG
    );
    assert_eq!(raster_caps(true) & (RASTERCAPS_WFOG | ZFOG), ZFOG);
    assert!(!backend::webgpu(), "tests run on the GL backend");
    let mut ctx = context();
    let at = 0x2000;
    device_caps(&mut ctx, at);
    assert_eq!(ctx.memory.read::<u32>(at + 9 * 4), raster_caps(false));
    assert_ne!(ctx.memory.read::<u32>(at + 9 * 4) & RASTERCAPS_WFOG, 0);
}

/// Direct3DCreate9Ex isn't available (Wine's dlls/d3d9/tests/d3d9ex.c accepts
/// D3DERR_NOTAVAILABLE and skips): the result and a null object, no IDirect3D9Ex.
#[test]
fn direct3dcreate9ex_not_available() {
    let mut ctx = context();
    let out = 0x2000;
    ctx.memory.write::<u32>(out, 0xdead_beef);
    assert_eq!(Direct3DCreate9Ex(&mut ctx, 32, out), 0x8876_086a);
    assert_eq!(ctx.memory.read::<u32>(out), 0);
}

/// DebugSetMute exists and does nothing (Wine's d3d9.spec exports it; d3d9_main.c's body is
/// empty): callable with no arguments and no effect on the stack it doesn't take.
#[test]
fn debug_set_mute_is_a_no_op() {
    let mut ctx = context();
    let esp = ctx.cpu.regs.esp;
    DebugSetMute(&mut ctx);
    assert_eq!(ctx.cpu.regs.esp, esp);
}

/// Direct3DShaderValidatorCreate9: Wine's stub validator (one object; Begin/Instruction/End
/// S_OK, QueryInterface E_NOINTERFACE), NULL when its methods aren't registered.
#[test]
fn shader_validator() {
    crate::test_util::in_own_process(concat!(module_path!(), "::shader_validator"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        assert_eq!(Direct3DShaderValidatorCreate9(&mut ctx), 0);
        use crate::d3d9_validator::{DLL, IDirect3DShaderValidator9 as V};
        for (i, m) in V::EXPORTS.iter().enumerate() {
            crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
        }
        let v = Direct3DShaderValidatorCreate9(&mut ctx);
        assert_ne!(v, 0);
        assert_eq!(Direct3DShaderValidatorCreate9(&mut ctx), v);
        assert_eq!(V::Begin(&mut ctx, v, 0, 0, 0), 0);
        assert_eq!(V::Instruction(&mut ctx, v, 0, 0, 0, 0), 0);
        assert_eq!(V::End(&mut ctx, v), 0);
        assert_eq!(V::QueryInterface(&mut ctx, v, 0x2000, 0x2010), 0x8000_4002);
        assert_eq!((V::AddRef(&mut ctx, v), V::Release(&mut ctx, v)), (2, 1));
    });
}

/// One D3DVERTEXELEMENT9 as bytes: stream 0, offset, type, method 0, usage, usage index.
fn element(offset: u16, ty: u8, usage: u8, index: u8) -> [u8; 8] {
    let o = offset.to_le_bytes();
    [0, 0, o[0], o[1], ty, 0, usage, index]
}

// provenance: wine-data dlls/d3d9/tests/device.c [fvf_to_decl_tests]
/// FVF -> declaration conversions from Wine's test_fvf_decl_conversion (fvf_to_decl_tests).
#[test]
fn fvf_to_declaration() {
    const END: [u8; 8] = [0xff, 0, 0, 0, 17, 0, 0, 0];
    let cases: &[(u32, &[[u8; 8]])] = &[
        (0x2, &[element(0, 2, 0, 0)]),
        (0x4002, &[element(0, 3, 0, 0)]),
        (0x4, &[element(0, 3, 9, 0)]),
        (
            0xe,
            &[
                element(0, 2, 0, 0),
                element(12, 3, 1, 0),
                element(28, 0, 2, 0),
            ],
        ),
        (
            0xe | 0x1000,
            &[
                element(0, 2, 0, 0),
                element(12, 3, 1, 0),
                element(28, 5, 2, 0),
            ],
        ),
        (
            0xe | 0x8000,
            &[
                element(0, 2, 0, 0),
                element(12, 3, 1, 0),
                element(28, 4, 2, 0),
            ],
        ),
        (0x6, &[element(0, 2, 0, 0), element(12, 0, 1, 0)]),
        (0x6 | 0x1000, &[element(0, 2, 0, 0), element(12, 5, 2, 0)]),
        (
            0x8 | 0x8000,
            &[
                element(0, 2, 0, 0),
                element(12, 4, 1, 0),
                element(16, 5, 2, 0),
            ],
        ),
        (0x10, &[element(0, 2, 3, 0)]),
        (0x20, &[element(0, 0, 4, 0)]),
        (0x40, &[element(0, 4, 10, 0)]),
        (0x80, &[element(0, 4, 10, 1)]),
        // XYZRHW | NORMAL | PSIZE | SPECULAR | TEX2 with TEXCOORDSIZE1(0) and TEXCOORDSIZE4(1).
        (
            0x4 | 0x10 | 0x20 | 0x80 | 0x200 | (3 << 16) | (2 << 18),
            &[
                element(0, 3, 9, 0),
                element(16, 2, 3, 0),
                element(28, 0, 4, 0),
                element(32, 4, 10, 1),
                element(36, 0, 5, 0),
                element(40, 3, 5, 1),
            ],
        ),
    ];
    for &(fvf, elements) in cases {
        let mut want: Vec<u8> = elements.iter().flatten().copied().collect();
        want.extend_from_slice(&END);
        assert_eq!(vdecl_convert_fvf(fvf), want, "fvf {fvf:#x}");
    }
}

// provenance: wine-data dlls/d3d9/tests/device.c test_fvf_decl_management (lines 844-~905) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// SetFVF binds a declaration shared per FVF that the device owns (Wine's
/// test_fvf_decl_management refcounts), GetFVF reports it, FVF 0 changes nothing.
#[test]
fn set_fvf_declarations() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_fvf_declarations"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        for (i, m) in IDirect3DVertexDeclaration9::EXPORTS.iter().enumerate() {
            crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
        }
        let dev = 0;
        let (out, fvf_out) = (0x2000, 0x2010);
        let get = |ctx: &mut Context| {
            assert_eq!(IDirect3DDevice9::GetVertexDeclaration(ctx, dev, out), S_OK);
            ctx.memory.read::<u32>(out)
        };
        let refs = |d: u32| lock().objects.get(&d).map(|o| o.refs);
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0x4), S_OK);
        let d1 = get(&mut ctx);
        let d2 = get(&mut ctx);
        assert_ne!(d1, 0);
        assert_eq!(d1, d2);
        assert_eq!(IDirect3DDevice9::GetFVF(&mut ctx, dev, fvf_out), S_OK);
        assert_eq!(ctx.memory.read::<u32>(fvf_out), 0x4);
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0x10), S_OK);
        let d3 = get(&mut ctx);
        assert_ne!(d3, d1);
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0x4), S_OK);
        assert_eq!(get(&mut ctx), d1);
        assert_eq!((refs(d1), refs(d3)), (Some(3), Some(1)));
        // FVF 0: the bound declaration stays.
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0), S_OK);
        assert_eq!(get(&mut ctx), d1);
        // A program's declaration (a lone NORMAL FLOAT3: Wine's decl_to_fvf_tests has no FVF
        // for it; a lone position would map, GetFVF's lone_position_fvf): GetFVF 0, and the
        // binding holds it without changing the program's count (device.c test_refcount).
        let elems = 0x3000;
        ctx.memory.write::<[u8; 8]>(elems, element(0, 2, 3, 0));
        ctx.memory
            .write::<[u8; 8]>(elems + 8, [0xff, 0, 0, 0, 17, 0, 0, 0]);
        assert_eq!(
            IDirect3DDevice9::CreateVertexDeclaration(&mut ctx, dev, elems, out),
            S_OK
        );
        let own = ctx.memory.read::<u32>(out);
        assert_eq!(
            IDirect3DDevice9::SetVertexDeclaration(&mut ctx, dev, own),
            S_OK
        );
        assert_eq!(refs(own), Some(1));
        assert_eq!(IDirect3DDevice9::GetFVF(&mut ctx, dev, fvf_out), S_OK);
        assert_eq!(ctx.memory.read::<u32>(fvf_out), 0);
        // SetFVF unbinds it (its reference goes) and leaves d1's count alone.
        assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0x4), S_OK);
        assert_eq!((refs(own), refs(d1)), (Some(1), Some(4)));
    });
}

/// A device made without an automatic depth buffer gets one from a Reset that asks for it
/// (Wine's test_reset: GetDepthStencilSurface S_OK, not NULL), sized as the back buffer.
#[test]
fn reset_adds_auto_depth() {
    in_own_process(concat!(module_path!(), "::reset_adds_auto_depth"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        for (i, m) in IDirect3DSurface9::EXPORTS.iter().enumerate() {
            crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
        }
        let bb = 0x9000_0001;
        {
            let mut st = lock();
            st.objects.insert(
                bb,
                surface(
                    640,
                    480,
                    D3DFMT_X8R8G8B8,
                    D3DUSAGE_RENDERTARGET,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            );
            st.backbuffer = bb;
        }
        let (pp_at, out) = (0x3000, 0x3100);
        assert_eq!(
            IDirect3DDevice9::GetDepthStencilSurface(&mut ctx, 0, out),
            D3DERR_NOTFOUND
        );
        let mut pp = [0u32; 14];
        (pp[0], pp[1], pp[2]) = (400, 300, D3DFMT_X8R8G8B8);
        (pp[9], pp[10]) = (1, D3DFMT_D24S8);
        ctx.memory.write(pp_at, pp);
        assert_eq!(IDirect3DDevice9::Reset(&mut ctx, 0, pp_at), S_OK);
        assert_eq!(
            IDirect3DDevice9::GetDepthStencilSurface(&mut ctx, 0, out),
            S_OK
        );
        let ds = ctx.memory.read::<u32>(out);
        assert_ne!(ds, 0);
        let st = lock();
        let o = &st.objects[&ds];
        assert_eq!((o.width, o.height, o.format), (400, 300, D3DFMT_D24S8));
        assert_eq!(st.auto_depth, ds);
    });
}

/// A lost device (the page lost the GPU: DEVICE_STATE), as Wine's d3d9 tests/device.c
/// test_lost_device sees it: lost, TestCooperativeLevel and Present answer D3DERR_DEVICELOST and
/// Reset fails with it, leaving the device as it was; once the page has a new device,
/// TestCooperativeLevel answers D3DERR_DEVICENOTRESET while Present still answers
/// D3DERR_DEVICELOST; Reset then succeeds and everything answers D3D_OK again.
#[test]
fn lost_device_until_reset() {
    in_own_process(concat!(module_path!(), "::lost_device_until_reset"), || {
        use std::sync::atomic::Ordering;
        let mut ctx = context();
        let (bb, ds, sc, level) = (0x9000_0001, 0x9000_0002, 0x9000_0003, 0x9000_0004);
        {
            let mut st = lock();
            st.objects.insert(
                bb,
                surface(
                    640,
                    480,
                    D3DFMT_X8R8G8B8,
                    D3DUSAGE_RENDERTARGET,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            );
            st.objects.insert(
                ds,
                surface(
                    640,
                    480,
                    D3DFMT_D24S8,
                    D3DUSAGE_DEPTHSTENCIL,
                    D3DPOOL_DEFAULT,
                    0,
                ),
            );
            st.objects.insert(
                sc,
                Object {
                    kind: Some(Kind::SwapChain),
                    children: vec![bb],
                    ..Default::default()
                },
            );
            // A managed level whose copy was freed (THESEUS_D3D9_COPIES=drop).
            let mut l = surface(64, 64, D3DFMT_A8R8G8B8, 0, 1, 0);
            l.dropped = true;
            st.objects.insert(level, l);
            st.backbuffer = bb;
            st.auto_depth = ds;
        }
        let pp_at = 0x3000;
        let mut pp = [0u32; 14];
        (pp[0], pp[1], pp[2], pp[8]) = (640, 480, D3DFMT_X8R8G8B8, 1);
        (pp[9], pp[10]) = (1, D3DFMT_D24S8);
        ctx.memory.write(pp_at, pp);
        let present = |ctx: &mut Context| IDirect3DDevice9::Present(ctx, 0, 0, 0, 0, 0);
        let chain_present =
            |ctx: &mut Context| IDirect3DSwapChain9::Present(ctx, sc, 0, 0, 0, 0, 0);
        assert_eq!(IDirect3DDevice9::TestCooperativeLevel(&mut ctx, 0), S_OK);

        DEVICE_STATE.store(DEVICE_LOST, Ordering::Release);
        assert_eq!(
            IDirect3DDevice9::TestCooperativeLevel(&mut ctx, 0),
            D3DERR_DEVICELOST
        );
        assert_eq!(present(&mut ctx), D3DERR_DEVICELOST);
        assert_eq!(chain_present(&mut ctx), D3DERR_DEVICELOST);
        let before = lock().present_params;
        ctx.memory.write(pp_at, [800u32, 600]);
        assert_eq!(
            IDirect3DDevice9::Reset(&mut ctx, 0, pp_at),
            D3DERR_DEVICELOST
        );
        assert_eq!(
            lock().present_params,
            before,
            "a lost Reset changed the device"
        );
        assert_eq!(DEVICE_STATE.load(Ordering::Acquire), DEVICE_LOST);

        DEVICE_STATE.store(DEVICE_NOT_RESET, Ordering::Release);
        assert_eq!(
            IDirect3DDevice9::TestCooperativeLevel(&mut ctx, 0),
            D3DERR_DEVICENOTRESET
        );
        assert_eq!(present(&mut ctx), D3DERR_DEVICELOST);
        assert_eq!(chain_present(&mut ctx), D3DERR_DEVICELOST);
        // Each poll while not reset is counted above the state byte, for the page.
        assert_eq!(
            DEVICE_STATE.load(Ordering::Acquire),
            DEVICE_NOT_RESET + 3 * POLL
        );
        assert_eq!(
            IDirect3DDevice9::TestCooperativeLevel(&mut ctx, 0),
            D3DERR_DEVICENOTRESET
        );
        assert_eq!(IDirect3DDevice9::Reset(&mut ctx, 0, pp_at), S_OK);
        assert_eq!(DEVICE_STATE.load(Ordering::Acquire), DEVICE_OK);
        assert_eq!(IDirect3DDevice9::TestCooperativeLevel(&mut ctx, 0), S_OK);
        {
            let st = lock();
            assert_eq!((st.present_params[0], st.present_params[1]), (800, 600));
            assert!(
                !st.objects[&level].dropped,
                "a freed level is told apart once"
            );
        }
        // Reset on a device that wasn't lost leaves it so.
        assert_eq!(IDirect3DDevice9::Reset(&mut ctx, 0, pp_at), S_OK);
        assert_eq!(DEVICE_STATE.load(Ordering::Acquire), DEVICE_OK);
    });
}

// provenance: wine-data dlls/d3d9/tests/device.c test_private_data (lines 8824-~8970)
/// Private data as Wine's test_private_data: an IUnknown entry must be pointer-sized, holds a
/// reference (released when freed, replaced, or with its resource), GetPrivateData reports the
/// size, D3DERR_MOREDATA for a short buffer, D3DERR_NOTFOUND for a GUID never set (nothing
/// written); a texture's data isn't its level's.
#[test]
fn private_data() {
    in_own_process(concat!(module_path!(), "::private_data"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        let (dev, surf, tex, level) = (0x9000_0001, 0x9000_0002, 0x9000_0003, 0x9000_0004);
        {
            let mut st = lock();
            for o in [dev, surf, tex] {
                st.objects.insert(
                    o,
                    Object {
                        refs: 1,
                        ..Default::default()
                    },
                );
            }
            st.objects.insert(
                level,
                Object {
                    parent: tex,
                    ..Default::default()
                },
            );
        }
        let refs = |o: u32| lock().objects.get(&o).map(|o| o.refs);
        let (guid, guid2, ptr, size, data) = (0x2000, 0x2010, 0x2020, 0x2024, 0x2030);
        ctx.memory.write::<[u8; 16]>(guid, [1; 16]);
        ctx.memory.write::<[u8; 16]>(guid2, [2; 16]);
        use IDirect3DSurface9 as S;
        for bad in [0, 5, 8] {
            assert_eq!(
                S::SetPrivateData(&mut ctx, surf, guid, dev, bad, 1),
                D3DERR_INVALIDCALL
            );
        }
        assert_eq!(S::SetPrivateData(&mut ctx, surf, guid, dev, 4, 1), S_OK);
        assert_eq!(refs(dev), Some(2));
        // A failing call leaves the old data.
        assert_eq!(
            S::SetPrivateData(&mut ctx, surf, guid, dev, 8, 1),
            D3DERR_INVALIDCALL
        );
        ctx.memory.write::<u32>(size, 8);
        assert_eq!(S::GetPrivateData(&mut ctx, surf, guid, ptr, size), S_OK);
        assert_eq!(ctx.memory.read::<u32>(ptr), dev);
        assert_eq!(ctx.memory.read::<u32>(size), 4);
        assert_eq!(refs(dev), Some(3));
        ctx.memory.write::<u32>(size, 1);
        ctx.memory.write::<u32>(ptr, 0xdead_beef);
        assert_eq!(
            S::GetPrivateData(&mut ctx, surf, guid, ptr, size),
            D3DERR_MOREDATA
        );
        assert_eq!(ctx.memory.read::<u32>(size), 4);
        assert_eq!(ctx.memory.read::<u32>(ptr), 0xdead_beef);
        ctx.memory.write::<u32>(size, 1);
        assert_eq!(S::GetPrivateData(&mut ctx, surf, guid, 0, size), S_OK);
        assert_eq!(ctx.memory.read::<u32>(size), 4);
        ctx.memory.write::<u32>(size, 0xdead_babe);
        assert_eq!(
            S::GetPrivateData(&mut ctx, surf, guid2, ptr, size),
            D3DERR_NOTFOUND
        );
        assert_eq!(ctx.memory.read::<u32>(size), 0xdead_babe);
        // Replacing it releases the old reference; freeing releases the new.
        assert_eq!(S::SetPrivateData(&mut ctx, surf, guid, surf, 4, 1), S_OK);
        assert_eq!((refs(dev), refs(surf)), (Some(2), Some(2)));
        assert_eq!(S::FreePrivateData(&mut ctx, surf, guid), S_OK);
        assert_eq!(refs(surf), Some(1));
        assert_eq!(S::FreePrivateData(&mut ctx, surf, guid), D3DERR_NOTFOUND);
        // Freeing the resource releases what it held.
        assert_eq!(S::SetPrivateData(&mut ctx, surf, guid, dev, 4, 1), S_OK);
        assert_eq!(refs(dev), Some(3));
        free(&mut ctx, surf);
        assert_eq!(refs(dev), Some(2));
        // Plain bytes; a texture's entry isn't its level's.
        ctx.memory.write::<[u32; 4]>(data, [1, 2, 3, 4]);
        assert_eq!(
            IDirect3DTexture9::SetPrivateData(&mut ctx, tex, guid, data, 16, 0),
            S_OK
        );
        ctx.memory.write::<[u32; 4]>(data, [0; 4]);
        ctx.memory.write::<u32>(size, 16);
        assert_eq!(
            S::GetPrivateData(&mut ctx, level, guid, data, size),
            D3DERR_NOTFOUND
        );
        assert_eq!(
            IDirect3DTexture9::GetPrivateData(&mut ctx, tex, guid, data, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 4]>(data), [1, 2, 3, 4]);
    });
}

/// What the backends don't do is said (faked.rs), never silent: a front buffer read-back
/// (issue 236). (A depth bias is applied: wgpu tests depth_bias_reaches_pipeline; issue 235.)
#[test]
fn silent_ignores_are_flagged() {
    in_own_process(
        concat!(module_path!(), "::silent_ignores_are_flagged"),
        || {
            let mut ctx = context();
            let hit = |what: &str| {
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.1 == "d3d9" && s.2.contains(what))
            };
            // A depth bias is applied by both backends: not a faked feature.
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, 0, 195, 1.0f32.to_bits()),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, 0, 175, 1.0f32.to_bits()),
                S_OK
            );
            assert!(!hit("DEPTHBIAS"));
            assert!(!hit("GetFrontBufferData"));
            IDirect3DDevice9::GetFrontBufferData(&mut ctx, 0, 0, 0);
            assert!(hit("GetFrontBufferData"));
            // (UpdateSurface copies its rectangle now: update_surface_copies_rect.)
        },
    );
}

/// MultiplyTransform: the argument times the current matrix (identity when none was set), into
/// the device's state, or the block being recorded. Wine: wined3d_stateblock_multiply_transform;
/// d3d9 tests/device.c test_multiply_transform.
#[test]
fn multiply_transform() {
    in_own_process(concat!(module_path!(), "::multiply_transform"), || {
        let mut ctx = context();
        let (a, b, out) = (0x2000, 0x2100, 0x2200);
        // A translation by (1, 2, 3) and a scale by 2, row-major (row vectors, D3D's).
        let mut t = IDENTITY;
        (t[12], t[13], t[14]) = (1.0, 2.0, 3.0);
        let mut s = IDENTITY;
        (s[0], s[5], s[10]) = (2.0, 2.0, 2.0);
        ctx.memory.write(a, t);
        ctx.memory.write(b, s);
        // Nothing set: identity times the argument.
        assert_eq!(
            IDirect3DDevice9::MultiplyTransform(&mut ctx, 0, 256, a),
            S_OK
        );
        assert_eq!(IDirect3DDevice9::GetTransform(&mut ctx, 0, 256, out), S_OK);
        assert_eq!(ctx.memory.read::<[f32; 16]>(out), t);
        // The argument on the left: scale times translation keeps the translation as is.
        assert_eq!(
            IDirect3DDevice9::MultiplyTransform(&mut ctx, 0, 256, b),
            S_OK
        );
        assert_eq!(IDirect3DDevice9::GetTransform(&mut ctx, 0, 256, out), S_OK);
        let m = ctx.memory.read::<[f32; 16]>(out);
        assert_eq!((m[0], m[5], m[10], m[15]), (2.0, 2.0, 2.0, 1.0));
        assert_eq!((m[12], m[13], m[14]), (1.0, 2.0, 3.0));
        assert_eq!(multiply_matrix(&t, &s)[12..15], [2.0, 4.0, 6.0]);
        // While a state block is recorded it still goes to the device, and isn't recorded.
        assert_eq!(IDirect3DDevice9::SetTransform(&mut ctx, 0, 256, a), S_OK);
        assert_eq!(IDirect3DDevice9::BeginStateBlock(&mut ctx, 0), S_OK);
        assert_eq!(
            IDirect3DDevice9::MultiplyTransform(&mut ctx, 0, 256, b),
            S_OK
        );
        assert!(
            lock()
                .recording
                .as_ref()
                .is_some_and(|r| !r.v.transforms.contains_key(&256))
        );
        assert_eq!(IDirect3DDevice9::GetTransform(&mut ctx, 0, 256, out), S_OK);
        let m = ctx.memory.read::<[f32; 16]>(out);
        assert_eq!((m[0], m[12]), (2.0, 1.0));
    });
}

/// Methods Wine leaves as FIXME stubs answer as Wine's do (dlls/d3d9/device.c): patches and
/// texture palettes are D3DERR_INVALIDCALL, not success or E_NOTIMPL.
#[test]
fn wine_fixme_stubs_answer_invalidcall() {
    let mut ctx = context();
    assert_eq!(
        IDirect3DDevice9::DeletePatch(&mut ctx, 0, 1),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::GetCurrentTexturePalette(&mut ctx, 0, 0x100),
        D3DERR_INVALIDCALL
    );
    assert_eq!(
        IDirect3DDevice9::GetPaletteEntries(&mut ctx, 0, 0, 0x100),
        D3DERR_INVALIDCALL
    );
}

/// Wine's d3d9 device.c test_getdc: GetDC for the GDI formats (not DXT1, L8 or P8), with *dc
/// untouched when refused; one DC per texture at a time (a second GetDC, a ReleaseDC of another
/// DC, either face of a cube); no DC while a face is locked, and no lock while a DC is out. Text
/// drawn through the DC lands in the surface's memory as R5G6B5.
#[test]
fn surface_get_dc_as_wine() {
    in_own_process(concat!(module_path!(), "::surface_get_dc_as_wine"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        crate::gdi32::font::use_wine_fonts();
        let (cube, face0, face1, plain, dxt, l8) = (
            0x9000_0001,
            0x9000_0002,
            0x9000_0003,
            0x9000_0004,
            0x9000_0005,
            0x9000_0006,
        );
        {
            let mut st = lock();
            let surface = |format, parent| {
                let (_, size) = image_size(format, 32, 16);
                Object {
                    refs: 1,
                    format,
                    width: 32,
                    height: 16,
                    size,
                    parent,
                    kind: Some(Kind::Surface),
                    ..Default::default()
                }
            };
            st.objects.insert(
                cube,
                Object {
                    refs: 1,
                    children: vec![face0, face1],
                    kind: Some(Kind::CubeTexture),
                    ..Default::default()
                },
            );
            st.objects.insert(face0, surface(D3DFMT_R5G6B5, cube));
            st.objects.insert(face1, surface(D3DFMT_R5G6B5, cube));
            st.objects.insert(plain, surface(D3DFMT_X8R8G8B8, 0));
            st.objects.insert(dxt, surface(D3DFMT_DXT1, 0));
            st.objects.insert(l8, surface(50, 0));
        }
        use IDirect3DSurface9 as S;
        let (dc_at, dc2_at, map) = (0x2000, 0x2004, 0x2010);
        for refused in [dxt, l8] {
            ctx.memory.write::<u32>(dc_at, 0x1234);
            assert_eq!(S::GetDC(&mut ctx, refused, dc_at), D3DERR_INVALIDCALL);
            assert_eq!(ctx.memory.read::<u32>(dc_at), 0x1234);
        }
        assert_eq!(S::GetDC(&mut ctx, plain, dc_at), S_OK);
        let dc = ctx.memory.read::<u32>(dc_at);
        assert_eq!(S::ReleaseDC(&mut ctx, plain, dc), S_OK);

        assert_eq!(S::GetDC(&mut ctx, face0, dc_at), S_OK);
        let dc = ctx.memory.read::<u32>(dc_at);
        ctx.memory.write::<u32>(dc2_at, 0x1234);
        assert_eq!(S::GetDC(&mut ctx, face0, dc2_at), D3DERR_INVALIDCALL);
        assert_eq!(ctx.memory.read::<u32>(dc2_at), 0x1234);
        assert_eq!(S::GetDC(&mut ctx, face1, dc2_at), D3DERR_INVALIDCALL);
        assert_eq!(S::ReleaseDC(&mut ctx, face1, dc), D3DERR_INVALIDCALL);
        assert_eq!(
            S::LockRect(&mut ctx, face0, map, 0, 0x10),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            S::LockRect(&mut ctx, face1, map, 0, 0x10),
            D3DERR_INVALIDCALL
        );

        // Text through the DC: black RGB565 ink on white.
        let bits = lock().objects[&face0].data;
        crate::guest::bytes_mut(&mut ctx.memory, bits, 32 * 16 * 2)
            .unwrap()
            .fill(0xff);
        let hdc = crate::gdi32::HDC::from_raw(dc);
        crate::gdi32::SetBkMode(&mut ctx, hdc, 1);
        let h: Vec<u8> = "H".encode_utf16().flat_map(u16::to_le_bytes).collect();
        crate::guest::write_bytes(&mut ctx.memory, 0x2100, &h);
        assert!(crate::gdi32::TextOutW(&mut ctx, hdc, 0, 0, 0x2100, 1));
        assert_eq!(S::ReleaseDC(&mut ctx, face0, dc), S_OK);
        assert_eq!(S::ReleaseDC(&mut ctx, face0, dc), D3DERR_INVALIDCALL);
        let px = crate::guest::bytes(&ctx.memory, bits, 32 * 16 * 2).unwrap();
        let ink = px.chunks_exact(2).filter(|p| *p == [0, 0]).count();
        assert!(ink > 8, "ink {ink}");
        assert!(px.chunks_exact(2).all(|p| p == [0, 0] || p == [0xff, 0xff]));

        // A face locked: no DC for any face; unlocked, GetDC again.
        assert_eq!(S::LockRect(&mut ctx, face1, map, 0, 0x10), S_OK);
        assert_eq!(S::GetDC(&mut ctx, face0, dc_at), D3DERR_INVALIDCALL);
        assert_eq!(S::UnlockRect(&mut ctx, face1), S_OK);
        assert_eq!(S::GetDC(&mut ctx, face0, dc_at), S_OK);
        let dc = ctx.memory.read::<u32>(dc_at);
        assert_eq!(S::ReleaseDC(&mut ctx, face0, dc), S_OK);

        // GetDC and ReleaseDC pairs leave no GDI objects behind (issue: each pair leaked a
        // bitmap object).
        let objects = || crate::gdi32::lock().objects.iter().count();
        let dcs = || crate::gdi32::lock().dcs.iter().count();
        let before = (objects(), dcs());
        for _ in 0..8 {
            assert_eq!(S::GetDC(&mut ctx, plain, dc_at), S_OK);
            let dc = ctx.memory.read::<u32>(dc_at);
            assert_eq!(S::ReleaseDC(&mut ctx, plain, dc), S_OK);
        }
        assert_eq!((objects(), dcs()), before);
        // A DC still out when its surface is released (through COM, to its last reference) is
        // freed with it.
        let out = 0x2020;
        // com::new_object finds the vtable in the program's layout, which a unit test has none
        // of: any address does, nothing calls through it.
        unsafe { crate::d3d9::IDirect3DSurface9::VTABLE = crate::test_util::RET };
        assert_eq!(
            crate::d3d9::IDirect3DDevice9::CreateOffscreenPlainSurface(
                &mut ctx,
                0,
                32,
                16,
                D3DFMT_X8R8G8B8,
                2, // D3DPOOL_SYSTEMMEM
                out,
                0
            ),
            S_OK
        );
        let made = ctx.memory.read::<u32>(out);
        assert_eq!(S::GetDC(&mut ctx, made, dc_at), S_OK);
        assert_eq!(dcs(), before.1 + 1);
        assert_eq!(S::Release(&mut ctx, made), 0);
        assert_eq!((objects(), dcs()), before);
        assert!(super::surface_dcs().iter().all(|&(s, _, _)| s != made));
    });
}
/// ValidateDevice as Wine's (dlls/wined3d/device.c wined3d_device_validate_device). Expected
/// values from Wine's tests: dlls/d3d9/tests/device.c test_filter (its rows without a texture:
/// a MINFILTER or MAGFILTER of D3DTEXF_NONE is D3DERR_UNSUPPORTEDTEXTUREFILTER and leaves the
/// pass count alone; point filters pass with a nonzero count; the pass count is seeded with 0
/// here, not 0xdeadbeef, so a count that isn't written shows) and dlls/d3d9/tests/visual.c
/// (depth on with a 32x32 depth-stencil and a 64x64 render target: D3DERR_CONFLICTINGRENDERSTATE
/// is one of the answers Wine's test accepts, and the one wined3d gives).
/// Found by: mutation (tools/mutation_check.py; ValidateDevice's tests checked neither).
// provenance: wine-data dlls/d3d9/tests/device.c test_filter, visual.c; depth sizes: clean (Wine 12.0-rc1 run)
#[test]
fn validate_device() {
    in_own_process(concat!(module_path!(), "::validate_device"), || {
        const D3DERR_UNSUPPORTEDTEXTUREFILTER: u32 = 0x8876_0822;
        const D3DERR_CONFLICTINGRENDERSTATE: u32 = 0x8876_0821;
        const NONE: u32 = 0;
        const POINT: u32 = 1;
        let mut ctx = context();
        reset_states(&mut lock(), false, 64, 64);
        let passes = 0x2000;
        use IDirect3DDevice9 as D;
        // (mag, min, mip, result): test_filter's rows without a texture.
        for (mag, min, mip, hr) in [
            (NONE, NONE, NONE, D3DERR_UNSUPPORTEDTEXTUREFILTER),
            (POINT, NONE, NONE, D3DERR_UNSUPPORTEDTEXTUREFILTER),
            (NONE, POINT, NONE, D3DERR_UNSUPPORTEDTEXTUREFILTER),
            (POINT, POINT, NONE, S_OK),
            (POINT, POINT, POINT, S_OK),
        ] {
            assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 5, mag), S_OK);
            assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 6, min), S_OK);
            assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 7, mip), S_OK);
            ctx.memory.write::<u32>(passes, 0);
            assert_eq!(
                D::ValidateDevice(&mut ctx, 0, passes),
                hr,
                "{mag} {min} {mip}"
            );
            if hr == S_OK {
                assert_ne!(ctx.memory.read::<u32>(passes), 0);
            } else {
                assert_eq!(ctx.memory.read::<u32>(passes), 0);
            }
        }
        // A NULL count: no write, still D3D_OK.
        assert_eq!(D::ValidateDevice(&mut ctx, 0, 0), S_OK);
        // visual.c: a 64x64 render target, a 32x32 depth-stencil. Depth off: valid.
        let (rt, ds) = (0x9000_0001, 0x9000_0002);
        {
            let mut st = lock();
            let fmt = D3DFMT_X8R8G8B8;
            st.objects.insert(
                rt,
                surface(64, 64, fmt, D3DUSAGE_RENDERTARGET, D3DPOOL_DEFAULT, 0),
            );
            st.objects.insert(
                ds,
                surface(32, 32, fmt, D3DUSAGE_DEPTHSTENCIL, D3DPOOL_DEFAULT, 0),
            );
            st.render_targets[0] = rt;
            st.depth_stencil = ds;
        }
        for rs in [7, 14, 52] {
            assert_eq!(D::SetRenderState(&mut ctx, 0, rs, 0), S_OK);
        }
        assert_eq!(D::ValidateDevice(&mut ctx, 0, passes), S_OK);
        for rs in [7, 14, 52] {
            assert_eq!(D::SetRenderState(&mut ctx, 0, rs, 1), S_OK);
            assert_eq!(
                D::ValidateDevice(&mut ctx, 0, passes),
                D3DERR_CONFLICTINGRENDERSTATE,
                "render state {rs}"
            );
            assert_eq!(D::SetRenderState(&mut ctx, 0, rs, 0), S_OK);
        }
        // Smaller in one dimension conflicts too; as large or larger doesn't (Wine 12.0-rc1:
        // deusex-web tools/wine_oracle/d3d9_oracle.c, a 64x64 render target, depth on).
        assert_eq!(D::SetRenderState(&mut ctx, 0, 7, 1), S_OK);
        for (w, h, hr) in [
            (64, 32, D3DERR_CONFLICTINGRENDERSTATE),
            (32, 64, D3DERR_CONFLICTINGRENDERSTATE),
            (64, 64, S_OK),
            (128, 128, S_OK),
        ] {
            if let Some(o) = lock().objects.get_mut(&ds) {
                (o.width, o.height) = (w, h);
            }
            assert_eq!(
                D::ValidateDevice(&mut ctx, 0, passes),
                hr,
                "depth-stencil {w}x{h}"
            );
        }
    });
}

/// Integer and boolean shader constants: 16 registers each; a count running past the end is
/// clamped, not refused; NULL data and a first register past the end are D3DERR_INVALIDCALL.
/// Expected values from Wine 12.0-rc1 (deusex-web tools/wine_oracle/d3d9_oracle.c through
/// tools/wine12.sh --display; output in d3d9_oracle.wine.txt:
/// SetPixelShaderConstantB(14, b, 4) = D3D_OK and registers 14-15 set, 12-13 untouched;
/// (12, 4), (15, 1) D3D_OK; (16, 1), (16, 0), (0, NULL, 1) D3DERR_INVALIDCALL;
/// GetPixelShaderConstantB(14, 4) D3D_OK, (16, 1) D3DERR_INVALIDCALL), as
/// dlls/wined3d/stateblock.c wined3d_stateblock_{set,get}_{vs,ps}_consts_{i,b} clamp.
/// Found by: mutation (tools/mutation_check.py; no test reached the end of the range).
// provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/d3d9_oracle.c)
#[test]
fn shader_constants_ib_clamp() {
    in_own_process(
        concat!(module_path!(), "::shader_constants_ib_clamp"),
        || {
            let mut ctx = context();
            reset_states(&mut lock(), false, 64, 64);
            use IDirect3DDevice9 as D;
            let (data, out) = (0x2000, 0x2100);
            for i in 0..4u32 {
                ctx.memory.write::<u32>(data + 4 * i, 1);
                ctx.memory
                    .write::<[i32; 4]>(data + 0x40 + 16 * i, [1, 2, 3, 4]);
            }
            for ps in [false, true] {
                let (set_b, get_b, set_i, get_i): (
                    fn(&mut Context, u32, u32, u32, u32) -> u32,
                    fn(&mut Context, u32, u32, u32, u32) -> u32,
                    fn(&mut Context, u32, u32, u32, u32) -> u32,
                    fn(&mut Context, u32, u32, u32, u32) -> u32,
                ) = if ps {
                    (
                        D::SetPixelShaderConstantB,
                        D::GetPixelShaderConstantB,
                        D::SetPixelShaderConstantI,
                        D::GetPixelShaderConstantI,
                    )
                } else {
                    (
                        D::SetVertexShaderConstantB,
                        D::GetVertexShaderConstantB,
                        D::SetVertexShaderConstantI,
                        D::GetVertexShaderConstantI,
                    )
                };
                assert_eq!(set_b(&mut ctx, 0, 14, data, 4), S_OK);
                for i in 0..4u32 {
                    ctx.memory.write::<u32>(out + 4 * i, 0x55);
                }
                assert_eq!(get_b(&mut ctx, 0, 12, out, 4), S_OK);
                let got: Vec<u32> = (0..4)
                    .map(|i| ctx.memory.read::<u32>(out + 4 * i))
                    .collect();
                assert_eq!(got, [0, 0, 1, 1]);
                assert_eq!(set_b(&mut ctx, 0, 12, data, 4), S_OK);
                assert_eq!(set_b(&mut ctx, 0, 15, data, 1), S_OK);
                assert_eq!(set_b(&mut ctx, 0, 16, data, 1), D3DERR_INVALIDCALL);
                assert_eq!(set_b(&mut ctx, 0, 16, data, 0), D3DERR_INVALIDCALL);
                assert_eq!(set_b(&mut ctx, 0, 0, 0, 1), D3DERR_INVALIDCALL);
                assert_eq!(get_b(&mut ctx, 0, 14, out, 4), S_OK);
                assert_eq!(get_b(&mut ctx, 0, 16, out, 1), D3DERR_INVALIDCALL);
                // The integer constants follow the same wined3d rule (WINED3D_MAX_CONSTS_I = 16).
                assert_eq!(set_i(&mut ctx, 0, 15, data + 0x40, 4), S_OK);
                assert_eq!(get_i(&mut ctx, 0, 15, out, 4), S_OK);
                assert_eq!(ctx.memory.read::<[i32; 4]>(out), [1, 2, 3, 4]);
                assert_eq!(set_i(&mut ctx, 0, 16, data + 0x40, 1), D3DERR_INVALIDCALL);
                assert_eq!(get_i(&mut ctx, 0, 16, out, 1), D3DERR_INVALIDCALL);
                assert_eq!(set_i(&mut ctx, 0, 0, 0, 1), D3DERR_INVALIDCALL);
            }
        },
    );
}

/// SetPrivateData with NULL data and size 0 stores an empty entry (D3D_OK; GetPrivateData then
/// reports size 0), for surfaces and vertex buffers alike. Expected values from Wine 12.0-rc1
/// (tools/wine_oracle/d3d9_oracle.c through tools/wine12.sh: SetPrivateData(NULL, 0) = D3D_OK,
/// GetPrivateData(NULL, &size) = D3D_OK with size 0), as wined3d_private_store_set_private_data
/// copies zero bytes. Found by: mutation (tools/mutation_check.py).
// provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/d3d9_oracle.c)
#[test]
fn private_data_null_empty() {
    in_own_process(concat!(module_path!(), "::private_data_null_empty"), || {
        let mut ctx = context();
        let (surf, vb, guid, size) = (0x9000_0002, 0x9000_0005, 0x2000, 0x2024);
        {
            let mut st = lock();
            for o in [surf, vb] {
                st.objects.insert(
                    o,
                    Object {
                        refs: 1,
                        ..Default::default()
                    },
                );
            }
        }
        ctx.memory.write::<[u8; 16]>(guid, [7; 16]);
        assert_eq!(
            IDirect3DSurface9::SetPrivateData(&mut ctx, surf, guid, 0, 0, 0),
            S_OK
        );
        ctx.memory.write::<u32>(size, 0xdead);
        assert_eq!(
            IDirect3DSurface9::GetPrivateData(&mut ctx, surf, guid, 0, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(size), 0);
        assert_eq!(
            IDirect3DVertexBuffer9::SetPrivateData(&mut ctx, vb, guid, 0, 0, 0),
            S_OK
        );
        ctx.memory.write::<u32>(size, 0xdead);
        assert_eq!(
            IDirect3DVertexBuffer9::GetPrivateData(&mut ctx, vb, guid, 0, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(size), 0);
    });
}

/// SetPriority/GetPriority as Wine's test_resource_priority (dlls/d3d9/tests/device.c): a
/// managed texture or buffer keeps its priority (SetPriority answers the previous one), other
/// pools answer 0 and keep nothing, surfaces always answer 0.
/// Found by: mutation (tools/mutation_check.py: SetPriority's result was never checked).
// provenance: wine-data dlls/d3d9/tests/device.c test_resource_priority
#[test]
fn resource_priority() {
    in_own_process(concat!(module_path!(), "::resource_priority"), || {
        let mut ctx = context();
        // (pool, can_set_priority): Wine's test_data.
        for (k, (pool, can)) in [(0u32, false), (2, false), (1, true), (3, false)]
            .into_iter()
            .enumerate()
        {
            let base = 0x9000_0100 + 0x10 * k as u32;
            let (tex, cube, vol, vb, ib, surf) =
                (base, base + 1, base + 2, base + 3, base + 4, base + 5);
            {
                let mut st = lock();
                for o in [tex, cube, vol, vb, ib, surf] {
                    st.objects.insert(
                        o,
                        Object {
                            refs: 1,
                            pool,
                            ..Default::default()
                        },
                    );
                }
            }
            type Pri = fn(&mut Context, u32, u32) -> u32;
            type Get = fn(&mut Context, u32) -> u32;
            let ifaces: [(u32, Pri, Get); 5] = [
                (
                    tex,
                    IDirect3DTexture9::SetPriority,
                    IDirect3DTexture9::GetPriority,
                ),
                (
                    cube,
                    IDirect3DCubeTexture9::SetPriority,
                    IDirect3DCubeTexture9::GetPriority,
                ),
                (
                    vol,
                    IDirect3DVolumeTexture9::SetPriority,
                    IDirect3DVolumeTexture9::GetPriority,
                ),
                (
                    vb,
                    IDirect3DVertexBuffer9::SetPriority,
                    IDirect3DVertexBuffer9::GetPriority,
                ),
                (
                    ib,
                    IDirect3DIndexBuffer9::SetPriority,
                    IDirect3DIndexBuffer9::GetPriority,
                ),
            ];
            for (o, set, get) in ifaces {
                assert_eq!(get(&mut ctx, o), 0, "pool {pool}");
                assert_eq!(set(&mut ctx, o, 1), 0, "pool {pool}");
                if can {
                    assert_eq!(get(&mut ctx, o), 1);
                    assert_eq!(set(&mut ctx, o, 2), 1);
                    assert_eq!(get(&mut ctx, o), 2);
                } else {
                    assert_eq!(get(&mut ctx, o), 0, "pool {pool}");
                }
            }
            assert_eq!(IDirect3DSurface9::GetPriority(&mut ctx, surf), 0);
            assert_eq!(IDirect3DSurface9::SetPriority(&mut ctx, surf, 1), 0);
            assert_eq!(IDirect3DSurface9::GetPriority(&mut ctx, surf), 0);
        }
    });
}

/// A Reset while a D3DPOOL_DEFAULT texture, surface or buffer the program made is alive: Wine
/// answers D3DERR_INVALIDCALL (device.c:1055-1100 reset_enum_callback; test_reset's "Reset
/// with a default-pool texture alive" checks); ours goes on, and says so through faked.rs
/// ("differs"). Managed and system-memory resources, the device's own back buffer, a texture's
/// levels and released objects don't block (none logged).
// provenance: wine-data dlls/d3d9/tests/device.c test_reset
#[test]
fn reset_with_default_pool_resources_is_logged() {
    in_own_process(
        concat!(
            module_path!(),
            "::reset_with_default_pool_resources_is_logged"
        ),
        || {
            let mut ctx = context();
            let logged = || {
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, area, what, _)| {
                        *kind == "differs" && *area == "d3d9" && what.starts_with("Reset with live")
                    })
            };
            let obj = |kind, pool, refs, implicit, parent| Object {
                kind: Some(kind),
                pool,
                refs,
                implicit,
                parent,
                ..Default::default()
            };
            {
                let mut st = lock();
                st.objects
                    .insert(0x9100_0001, obj(Kind::Surface, D3DPOOL_DEFAULT, 1, true, 0));
                st.objects.insert(
                    0x9100_0002,
                    obj(Kind::Texture, 1 /* D3DPOOL_MANAGED */, 1, false, 0),
                );
                st.objects.insert(
                    0x9100_0003,
                    obj(Kind::Surface, D3DPOOL_DEFAULT, 1, false, 0x9100_0002),
                );
                st.objects.insert(
                    0x9100_0004,
                    obj(
                        Kind::VertexBuffer,
                        2, /* D3DPOOL_SYSTEMMEM */
                        1,
                        false,
                        0,
                    ),
                );
                st.objects.insert(
                    0x9100_0005,
                    obj(Kind::Texture, D3DPOOL_DEFAULT, 0, false, 0),
                );
                assert_eq!(reset_blockers(&st), 0);
            }
            let pp_at = 0x3000;
            let mut pp = [0u32; 14];
            (pp[0], pp[1], pp[2]) = (640, 480, D3DFMT_X8R8G8B8);
            ctx.memory.write(pp_at, pp);
            assert_eq!(IDirect3DDevice9::Reset(&mut ctx, 0, pp_at), S_OK);
            assert!(!logged(), "nothing Wine's Reset refuses");
            for (at, kind) in [
                (0x9200_0001, Kind::Texture),
                (0x9200_0002, Kind::Surface),
                (0x9200_0003, Kind::VertexBuffer),
            ] {
                lock()
                    .objects
                    .insert(at, obj(kind, D3DPOOL_DEFAULT, 1, false, 0));
            }
            assert_eq!(reset_blockers(&lock()), 3);
            ctx.memory.write(pp_at, pp);
            assert_eq!(IDirect3DDevice9::Reset(&mut ctx, 0, pp_at), S_OK);
            assert!(
                logged(),
                "a default-pool texture alive at Reset: logged as differs"
            );
        },
    );
}
