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
