//! Unit tests for `IDirect3DSurface9::GetDC` DIBSECTION header fields (`biCompression`,
//! `biSizeImage`, RGB masks for 16-bit 555/565) and cube-face `GetDC` / `UnlockRect` aliasing
//! (Wine: `dlls/d3d9/tests/device.c` `test_getdc`).

use super::*;
use crate::test_util::in_own_process;

fn setup() -> (Context, u32) {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x0020_0000);
    unsafe {
        IDirect3DDevice9::VTABLE = crate::test_util::RET;
        IDirect3DCubeTexture9::VTABLE = crate::test_util::RET;
        IDirect3DSurface9::VTABLE = crate::test_util::RET;
    }
    let mut st = lock();
    *st = State::default();
    reset_states(&mut st, true, 640, 480);
    drop(st);
    let dev = create(&mut ctx, Kind::Device, Object::default());
    lock().device = dev;
    (ctx, dev)
}

#[test]
fn getdc_dibsection_header_sets_bi_bitfields_for_16bit_and_zero_size_image() {
    in_own_process(
        concat!(
            module_path!(),
            "::getdc_dibsection_header_sets_bi_bitfields_for_16bit_and_zero_size_image"
        ),
        || {
            let (mut ctx, dev) = setup();
            let out_surf = 0x2000u32;
            let out_dc = 0x2010u32;
            let out_dib = 0x2100u32;
            // (format, bit_count, expected_compression, expected_masks)
            let cases = [
                (D3DFMT_A8R8G8B8, 32u16, 0u32, [0u32, 0, 0]),
                (D3DFMT_X8R8G8B8, 32, 0, [0, 0, 0]),
                (D3DFMT_R5G6B5, 16, 3, [0xf800, 0x07e0, 0x001f]),
                (24, 16, 3, [0x7c00, 0x03e0, 0x001f]), // X1R5G5B5
                (25, 16, 3, [0x7c00, 0x03e0, 0x001f]), // A1R5G5B5
                (20, 24, 0, [0, 0, 0]),                // R8G8B8
            ];
            for (fmt, bpp, comp, masks) in cases {
                assert_eq!(
                    IDirect3DDevice9::CreateOffscreenPlainSurface(
                        &mut ctx, dev, 64, 64, fmt, 2, out_surf, 0
                    ),
                    S_OK,
                    "fmt={fmt}"
                );
                let surf = ctx.memory.read::<u32>(out_surf);
                assert_eq!(IDirect3DSurface9::GetDC(&mut ctx, surf, out_dc), S_OK);
                let dc = ctx.memory.read::<u32>(out_dc);
                let bmp = crate::gdi32::GetCurrentObject(
                    &mut ctx,
                    crate::gdi32::HDC::from_raw(dc),
                    7, // OBJ_BITMAP
                );
                let sz = crate::gdi32::GetObjectA(&mut ctx, bmp, 84, out_dib);
                assert_eq!(sz, 84, "DIBSECTION size for fmt={fmt}");
                // BITMAPINFOHEADER starts at offset 24 in DIBSECTION.
                let bi_bit_count = ctx.memory.read::<u16>(out_dib + 24 + 14);
                let bi_compression = ctx.memory.read::<u32>(out_dib + 24 + 16);
                let bi_size_image = ctx.memory.read::<u32>(out_dib + 24 + 20);
                let ds_bitfields = ctx.memory.read::<[u32; 3]>(out_dib + 64);
                assert_eq!(bi_bit_count, bpp, "fmt={fmt}");
                assert_eq!(bi_compression, comp, "biCompression fmt={fmt}");
                assert_eq!(bi_size_image, 0, "biSizeImage fmt={fmt}");
                assert_eq!(ds_bitfields, masks, "dsBitfields fmt={fmt}");
                assert_eq!(IDirect3DSurface9::ReleaseDC(&mut ctx, surf, dc), S_OK);
                release(&mut ctx, surf);
            }
            release(&mut ctx, dev);
        },
    );
}

#[test]
fn cube_face_unlock_rect_succeeds_while_sibling_face_holds_dc() {
    in_own_process(
        concat!(
            module_path!(),
            "::cube_face_unlock_rect_succeeds_while_sibling_face_holds_dc"
        ),
        || {
            let (mut ctx, dev) = setup();
            let out_cube = 0x2000u32;
            let out_s1 = 0x2010u32;
            let out_s2 = 0x2014u32;
            let out_dc = 0x2020u32;
            let out_lr = 0x2030u32;

            assert_eq!(
                IDirect3DDevice9::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    64,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    1,
                    out_cube,
                    0
                ),
                S_OK
            );
            let cube = ctx.memory.read::<u32>(out_cube);
            assert_eq!(
                IDirect3DCubeTexture9::GetCubeMapSurface(&mut ctx, cube, 0, 0, out_s1),
                S_OK
            );
            assert_eq!(
                IDirect3DCubeTexture9::GetCubeMapSurface(&mut ctx, cube, 3, 2, out_s2),
                S_OK
            );
            let s1 = ctx.memory.read::<u32>(out_s1);
            let s2 = ctx.memory.read::<u32>(out_s2);

            // Unlocking an unlocked cube surface fails when no DC is out on the cube texture.
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, s1),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, s2),
                D3DERR_INVALIDCALL
            );

            // While s1 holds a DC, LockRect on s2 fails, but UnlockRect on s2 succeeds
            // (Wine: WINED3D_TEXTURE_DC_IN_USE), and ReleaseDC on s1 still succeeds.
            assert_eq!(IDirect3DSurface9::GetDC(&mut ctx, s1, out_dc), S_OK);
            let dc = ctx.memory.read::<u32>(out_dc);
            assert_eq!(
                IDirect3DSurface9::LockRect(&mut ctx, s2, out_lr, 0, 0x10),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, s2), S_OK);
            assert_eq!(IDirect3DSurface9::ReleaseDC(&mut ctx, s1, dc), S_OK);
            // After ReleaseDC, UnlockRect on s2 fails again.
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, s2),
                D3DERR_INVALIDCALL
            );

            // Symmetric case: s2 holds DC, UnlockRect on s1 succeeds.
            assert_eq!(IDirect3DSurface9::GetDC(&mut ctx, s2, out_dc), S_OK);
            let dc2 = ctx.memory.read::<u32>(out_dc);
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, s1), S_OK);
            assert_eq!(IDirect3DSurface9::ReleaseDC(&mut ctx, s2, dc2), S_OK);
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, s1),
                D3DERR_INVALIDCALL
            );

            release(&mut ctx, s2);
            release(&mut ctx, s1);
            release(&mut ctx, cube);
            release(&mut ctx, dev);
        },
    );
}
