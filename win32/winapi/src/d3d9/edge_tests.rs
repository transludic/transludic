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
