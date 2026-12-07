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
