// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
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
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).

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

/// UpdateSurface's rows: the source rectangle at the destination point, each surface at its
/// own pitch; DXT rectangles in whole blocks; a rectangle outside either surface, empty or off
/// the block edges copies nothing (D3DERR_INVALIDCALL), as in wined3d.
#[test]
fn update_surface_rects() {
    // 8x8 A8R8G8B8 (pitch 32) to 16x4 (pitch 64): rect (2,1)-(5,3) at (10,2).
    let rows = surface_copy(
        D3DFMT_A8R8G8B8,
        (8, 8),
        (16, 4),
        Some([2, 1, 5, 3]),
        Some([10, 2]),
    )
    .unwrap();
    assert_eq!(
        rows,
        vec![(32 + 8, 2 * 64 + 40, 12), (64 + 8, 3 * 64 + 40, 12)]
    );
    // No rect: as much as fits at the point.
    let rows = surface_copy(D3DFMT_A8R8G8B8, (8, 8), (16, 4), None, Some([12, 1])).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], (0, 64 + 48, 16));
    // DXT1: 4x4 blocks of 8 bytes; a 16x16 surface's pitch is 32.
    let rows = surface_copy(
        D3DFMT_DXT1,
        (16, 16),
        (16, 16),
        Some([4, 8, 12, 16]),
        Some([0, 4]),
    )
    .unwrap();
    assert_eq!(rows, vec![(2 * 32 + 8, 32, 16), (3 * 32 + 8, 2 * 32, 16)]);
    // A partial block at the surface's own edge is allowed.
    assert!(
        surface_copy(
            D3DFMT_DXT1,
            (6, 6),
            (6, 6),
            Some([4, 4, 6, 6]),
            Some([4, 4])
        )
        .is_some()
    );
    for (rect, point) in [
        (Some([2, 1, 9, 3]), None),         // past the source's right edge
        (Some([2, 1, 2, 3]), None),         // empty
        (Some([0, 0, 8, 8]), Some([9, 0])), // past the destination
        (Some([-1, 0, 4, 4]), None),
        (Some([0, 0, 4, 4]), Some([-1, 0])),
    ] {
        assert!(
            surface_copy(D3DFMT_A8R8G8B8, (8, 8), (16, 4), rect, point).is_none(),
            "{rect:?} {point:?}"
        );
    }
    assert!(surface_copy(D3DFMT_DXT1, (16, 16), (16, 16), Some([2, 0, 8, 4]), None).is_none());
}

/// UpdateSurface copies the rectangle's texels only, at the point; formats must match.
#[test]
fn update_surface_copies_rect() {
    in_own_process(
        concat!(module_path!(), "::update_surface_copies_rect"),
        || {
            let mut ctx = context();
            let (rect, point) = (0x2100, 0x2200);
            let mut n = 0x9000_0010;
            let mut make = |w, h, f| {
                n += 1;
                let mut o = surface(w, h, f, 0, 2, 0);
                o.data = 0x8000 + (n - 0x9000_0010) * 0x1000;
                let data = o.data;
                lock().objects.insert(n, o);
                (n, data)
            };
            let (src, sd) = make(4, 4, D3DFMT_A8R8G8B8);
            let (dst, dd) = make(8, 2, D3DFMT_A8R8G8B8);
            let (other, _) = make(8, 2, D3DFMT_X8R8G8B8);
            for i in 0..16u32 {
                ctx.memory.write::<u32>(sd + 4 * i, 0x100 + i);
            }
            ctx.memory.write::<[i32; 4]>(rect, [1, 2, 3, 4]);
            ctx.memory.write::<[i32; 2]>(point, [5, 0]);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, 0, src, rect, dst, point),
                S_OK
            );
            let px = |ctx: &Context, x: u32, y: u32| ctx.memory.read::<u32>(dd + y * 32 + x * 4);
            assert_eq!(
                [
                    px(&ctx, 5, 0),
                    px(&ctx, 6, 0),
                    px(&ctx, 5, 1),
                    px(&ctx, 6, 1)
                ],
                [0x109, 0x10a, 0x10d, 0x10e]
            );
            assert_eq!([px(&ctx, 4, 0), px(&ctx, 7, 0), px(&ctx, 0, 1)], [0, 0, 0]);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, 0, src, 0, other, 0),
                D3DERR_INVALIDCALL
            );
        },
    );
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

// provenance: wine-data dlls/d3d9/tests/device.c [fvf_to_decl_tests] (LGPL-2.1-or-later)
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
        // A program's declaration: GetFVF 0, and the binding holds a reference.
        let elems = 0x3000;
        ctx.memory.write::<[u8; 8]>(elems, element(0, 2, 0, 0));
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
        assert_eq!(refs(own), Some(2));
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

/// What the backends don't do is said (faked.rs), never silent: a depth bias (issue 235), a front
/// buffer read-back (issue 236).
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
            assert!(!hit("D3DRS_DEPTHBIAS"));
            // The defaults (0) are what the backends draw with: not flagged.
            assert_eq!(IDirect3DDevice9::SetRenderState(&mut ctx, 0, 195, 0), S_OK);
            assert_eq!(IDirect3DDevice9::SetRenderState(&mut ctx, 0, 175, 0), S_OK);
            assert!(!hit("DEPTHBIAS"));
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, 0, 195, 1.0f32.to_bits()),
                S_OK
            );
            assert!(hit("D3DRS_DEPTHBIAS"));
            assert_eq!(
                IDirect3DDevice9::SetRenderState(&mut ctx, 0, 175, 1.0f32.to_bits()),
                S_OK
            );
            assert!(hit("D3DRS_SLOPESCALEDEPTHBIAS"));
            assert!(!hit("GetFrontBufferData"));
            IDirect3DDevice9::GetFrontBufferData(&mut ctx, 0, 0, 0);
            assert!(hit("GetFrontBufferData"));
            // (UpdateSurface copies its rectangle now: update_surface_copies_rect.)
        },
    );
}

/// LockRect's dirty rectangle: clamped into the surface and out to whole DXT blocks; locks
/// since the upload unite; a lock of the whole surface (no rectangle) is all of it.
#[test]
fn lock_dirty_rect() {
    assert_eq!(
        lock_extent(D3DFMT_A8R8G8B8, 64, 32, [8, 4, 24, 6]),
        [8, 4, 24, 6]
    );
    assert_eq!(
        lock_extent(D3DFMT_A8R8G8B8, 64, 32, [-5, 30, 100, 40]),
        [0, 30, 64, 32]
    );
    assert_eq!(
        lock_extent(D3DFMT_DXT1, 64, 32, [5, 6, 9, 10]),
        [4, 4, 12, 12]
    );
    assert_eq!(lock_extent(D3DFMT_DXT1, 6, 6, [5, 5, 6, 6]), [4, 4, 6, 6]);
    let nothing = Some([0; 4]);
    assert_eq!(
        union_rect(nothing, Some([8, 4, 24, 6])),
        Some([8, 4, 24, 6])
    );
    assert_eq!(
        union_rect(Some([8, 4, 24, 6]), Some([0, 10, 4, 12])),
        Some([0, 4, 24, 12])
    );
    assert_eq!(union_rect(Some([8, 4, 24, 6]), None), None);
    assert_eq!(union_rect(None, Some([8, 4, 24, 6])), None);
    assert_eq!(union_rect(nothing, None), None);
}

/// SetStreamSourceFreq's rules, as wined3d's: INSTANCEDATA with INDEXEDDATA, INSTANCEDATA on
/// stream 0 and a zero divider are invalid calls; the flags and the frequency's 23 bits are
/// kept; Get returns them.
#[test]
fn stream_source_freq() {
    in_own_process(concat!(module_path!(), "::stream_source_freq"), || {
        let mut ctx = context();
        let (idx, inst) = (STREAMSOURCE_INDEXEDDATA, STREAMSOURCE_INSTANCEDATA);
        assert_eq!(stream_freq(0, idx | 40), Some(idx | 40));
        assert_eq!(stream_freq(1, inst | 1), Some(inst | 1));
        assert_eq!(stream_freq(0, inst | 1), None);
        assert_eq!(stream_freq(1, idx | inst | 1), None);
        assert_eq!(stream_freq(1, 0), None);
        assert_eq!(stream_freq(16, 1), None);
        assert_eq!(stream_freq(2, 0x1fff_ffff), Some(0x7f_ffff));
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 1, inst | 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 0, inst | 1),
            D3DERR_INVALIDCALL
        );
        let out = 0x2000;
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 1, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), inst | 1);
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 16, out),
            D3DERR_INVALIDCALL
        );
    });
}

/// D3DUSAGE_AUTOGENMIPMAP as Wine's d3d9: one level seen, the chain kept for the backends where
/// the format renders and filters; volumes, system memory and Levels > 1 refused; level-0 writes
/// mark the mipmaps for generation and GenerateMipSubLevels (or the next draw) generates them;
/// the filter type is LINEAR, NONE refused.
#[test]
fn autogen_mipmaps() {
    in_own_process(concat!(module_path!(), "::autogen_mipmaps"), || {
        let mut ctx = context();
        const AUTOGEN: u32 = D3DUSAGE_AUTOGENMIPMAP;
        assert_eq!(
            texture_levels(256, 64, 1, 0, AUTOGEN, D3DFMT_A8R8G8B8),
            (1, 9)
        );
        assert_eq!(
            texture_levels(256, 64, 1, 1, AUTOGEN, D3DFMT_A8R8G8B8),
            (1, 9)
        );
        assert_eq!(texture_levels(256, 64, 1, 0, AUTOGEN, D3DFMT_DXT1), (1, 0));
        assert_eq!(texture_levels(256, 64, 1, 0, 0, D3DFMT_A8R8G8B8), (9, 0));
        assert_eq!(texture_levels(256, 64, 1, 3, 0, D3DFMT_A8R8G8B8), (3, 0));
        let (out, dev) = (0x2000, 0);
        let create = |ctx: &mut Context, levels, usage, pool| {
            IDirect3DDevice9::CreateTexture(
                ctx,
                dev,
                64,
                64,
                levels,
                usage,
                D3DFMT_A8R8G8B8,
                pool,
                out,
                0,
            )
        };
        assert_eq!(create(&mut ctx, 2, AUTOGEN, 1), D3DERR_INVALIDCALL);
        assert_eq!(create(&mut ctx, 0, AUTOGEN, 2), D3DERR_INVALIDCALL);
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                &mut ctx,
                dev,
                8,
                8,
                8,
                0,
                AUTOGEN,
                D3DFMT_A8R8G8B8,
                1,
                out,
                0
            ),
            D3DERR_INVALIDCALL
        );
        // A texture with its level 0, as create_texture makes them.
        let (tex, level0) = (0x9100_0001, 0x9100_0002);
        {
            let mut st = lock();
            st.objects.insert(
                tex,
                Object {
                    kind: Some(Kind::Texture),
                    width: 64,
                    height: 64,
                    format: D3DFMT_A8R8G8B8,
                    usage: AUTOGEN,
                    pool: 1,
                    gen_levels: 7,
                    autogen_filter: 2,
                    children: vec![level0],
                    ..Default::default()
                },
            );
            let mut l = surface(64, 64, D3DFMT_A8R8G8B8, AUTOGEN, 1, tex);
            l.kind = Some(Kind::Surface);
            st.objects.insert(level0, l);
        }
        assert_eq!(IDirect3DTexture9::GetLevelCount(&mut ctx, tex), 1);
        unlock_rect(level0);
        assert!(lock().autogen_dirty.contains(&tex));
        // Another texture's writes don't mark it; a texture without the flag isn't marked.
        lock().autogen_dirty.clear();
        lock().objects.get_mut(&tex).unwrap().gen_levels = 0;
        unlock_rect(level0);
        assert!(lock().autogen_dirty.is_empty());
        lock().objects.get_mut(&tex).unwrap().gen_levels = 7;
        // GenerateMipSubLevels with nothing written since: nothing to do.
        IDirect3DTexture9::GenerateMipSubLevels(&mut ctx, tex);
        assert!(lock().autogen_dirty.is_empty());
        assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, tex), 2);
        assert_eq!(
            IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, tex, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, tex, 1),
            S_OK
        );
        assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, tex), 1);
        assert_eq!(
            IDirect3DVolumeTexture9::SetAutoGenFilterType(&mut ctx, tex, 2),
            D3DERR_INVALIDCALL
        );
    });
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

/// A Reset while a D3DPOOL_DEFAULT texture, surface or buffer the program made is alive: Wine
/// answers D3DERR_INVALIDCALL (device.c:1055-1100 reset_enum_callback; test_reset's "Reset
/// with a default-pool texture alive" checks); ours goes on, and says so through faked.rs
/// ("differs"). Managed and system-memory resources, the device's own back buffer, a texture's
/// levels and released objects don't block (none logged).
// provenance: wine-data dlls/d3d9/tests/device.c test_reset (LGPL-2.1-or-later)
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
