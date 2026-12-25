//! C20: AddDirtyRect with a sub-rectangle must mark every mip level of the face dirty (with the
//! rectangle scaled down per level) so UpdateTexture copies lower mip levels, not only level 0.
// Wine: dlls/wined3d/device.c wined3d_device_update_texture

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const RECT: u32 = 0x5040;
const LOCKED: u32 = 0x5060;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DCubeTexture9::VTABLE = ret;
    }
    ctx
}

fn device(ctx: &mut Context) -> (u32, u32) {
    let d3d = Direct3DCreate9(ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(PP, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x100, 0x40, PP, OUT),
        S_OK
    );
    (d3d, ctx.memory.read::<u32>(OUT))
}

fn fill_surface_u32(ctx: &mut Context, surf: u32, w: u32, h: u32, val: u32, flags: u32) {
    assert_eq!(
        IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, flags),
        S_OK
    );
    let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
    for y in 0..h {
        for x in 0..w {
            ctx.memory.write::<u32>(bits + y * pitch + x * 4, val);
        }
    }
    assert_eq!(IDirect3DSurface9::UnlockRect(ctx, surf), S_OK);
}

fn read_surface_pixel(ctx: &Context, surf: u32, x: u32, y: u32) -> u32 {
    let o = lock().objects.get(&surf).cloned().unwrap();
    let (pitch, _) = image_size(o.format, o.width, o.height);
    ctx.memory.read::<u32>(o.data + y * pitch + x * 4)
}

#[test]
fn add_dirty_rect_propagates_scaled_rect_to_lower_mips_and_cube_faces() {
    in_own_process(
        concat!(
            module_path!(),
            "::add_dirty_rect_propagates_scaled_rect_to_lower_mips_and_cube_faces"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            // 1. 2D 16x16 texture with 3 mip levels (16x16, 8x8, 4x4).
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    OUT,
                    0
                ),
                S_OK
            );
            let src = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let dst = ctx.memory.read::<u32>(OUT);

            // Clear initial dirty flags via UpdateTexture (both start zeroed).
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);

            // Write distinct values to all 3 mip levels using D3DLOCK_NO_DIRTY_UPDATE.
            let mut src_levels = [0u32; 3];
            let mut dst_levels = [0u32; 3];
            for lvl in 0..3u32 {
                let dim = 16 >> lvl;
                assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, src, lvl, OUT), S_OK);
                src_levels[lvl as usize] = ctx.memory.read::<u32>(OUT);
                assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, dst, lvl, OUT), S_OK);
                dst_levels[lvl as usize] = ctx.memory.read::<u32>(OUT);
                fill_surface_u32(
                    ctx,
                    src_levels[lvl as usize],
                    dim,
                    dim,
                    0x1111_0000 + lvl + 1,
                    D3DLOCK_NO_DIRTY_UPDATE,
                );
            }

            // Mark [4, 4, 12, 12] dirty on level 0 -> should scale to [2,2,6,6] on level 1
            // and [1,1,3,3] on level 2.
            ctx.memory.write(RECT, [4i32, 4, 12, 12]);
            assert_eq!(IDirect3DTexture9::AddDirtyRect(ctx, src, RECT), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);

            // Level 0 (16x16): inside [4..12, 4..12] copied, outside untouched.
            assert_eq!(read_surface_pixel(ctx, dst_levels[0], 4, 4), 0x1111_0001);
            assert_eq!(read_surface_pixel(ctx, dst_levels[0], 11, 11), 0x1111_0001);
            assert_eq!(read_surface_pixel(ctx, dst_levels[0], 3, 4), 0);
            assert_eq!(read_surface_pixel(ctx, dst_levels[0], 12, 12), 0);

            // Level 1 (8x8): inside [2..6, 2..6] copied, outside untouched.
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 2, 2), 0x1111_0002);
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 5, 5), 0x1111_0002);
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 1, 2), 0);
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 6, 6), 0);

            // Level 2 (4x4): inside [1..3, 1..3] copied, outside untouched.
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 1, 1), 0x1111_0003);
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 2, 2), 0x1111_0003);
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 0, 1), 0);
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 3, 3), 0);

            // 2. Cube texture: AddDirtyRect on face 2 propagates to face 2's lower mips only.
            assert_eq!(
                IDirect3DDevice9::CreateCubeTexture(
                    ctx,
                    dev,
                    8,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    OUT,
                    0
                ),
                S_OK
            );
            let csrc = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateCubeTexture(
                    ctx,
                    dev,
                    8,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let cdst = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, csrc, cdst), S_OK);

            // Fill face 2 and face 3 across all 3 mips with D3DLOCK_NO_DIRTY_UPDATE.
            for face in [2u32, 3] {
                for lvl in 0..3u32 {
                    let dim = 8 >> lvl;
                    assert_eq!(
                        IDirect3DCubeTexture9::GetCubeMapSurface(ctx, csrc, face, lvl, OUT),
                        S_OK
                    );
                    let s = ctx.memory.read::<u32>(OUT);
                    fill_surface_u32(
                        ctx,
                        s,
                        dim,
                        dim,
                        0x2200_0000 + face * 0x10 + lvl,
                        D3DLOCK_NO_DIRTY_UPDATE,
                    );
                    IDirect3DSurface9::Release(ctx, s);
                }
            }
            ctx.memory.write(RECT, [4i32, 0, 8, 4]);
            assert_eq!(
                IDirect3DCubeTexture9::AddDirtyRect(ctx, csrc, 2, RECT),
                S_OK
            );
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, csrc, cdst), S_OK);

            // Face 2 level 1 (4x4): [2..4, 0..2] updated; [0, 0] untouched.
            assert_eq!(
                IDirect3DCubeTexture9::GetCubeMapSurface(ctx, cdst, 2, 1, OUT),
                S_OK
            );
            let f2l1 = ctx.memory.read::<u32>(OUT);
            assert_eq!(read_surface_pixel(ctx, f2l1, 2, 0), 0x2200_0021);
            assert_eq!(read_surface_pixel(ctx, f2l1, 0, 0), 0);
            // Face 2 level 2 (2x2): [1..2, 0..1] updated.
            assert_eq!(
                IDirect3DCubeTexture9::GetCubeMapSurface(ctx, cdst, 2, 2, OUT),
                S_OK
            );
            let f2l2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(read_surface_pixel(ctx, f2l2, 1, 0), 0x2200_0022);
            // Face 3 level 1 must remain untouched.
            assert_eq!(
                IDirect3DCubeTexture9::GetCubeMapSurface(ctx, cdst, 3, 1, OUT),
                S_OK
            );
            let f3l1 = ctx.memory.read::<u32>(OUT);
            assert_eq!(read_surface_pixel(ctx, f3l1, 2, 0), 0);

            // 3. DXT1 16x16 (3 mips: 16x16, 8x8, 4x4): AddDirtyRect [4,4,12,12] block-aligns
            // lower mips (level 1 -> [0,0,8,8], level 2 -> [0,0,4,4]).
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    format::fmt::DXT1,
                    D3DPOOL_SYSTEMMEM,
                    OUT,
                    0
                ),
                S_OK
            );
            let dxt_src = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    3,
                    0,
                    format::fmt::DXT1,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let dxt_dst = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::UpdateTexture(ctx, dev, dxt_src, dxt_dst),
                S_OK
            );
            // Write non-zero sentinel into level 2 (4x4 = 1 block = 8 bytes) with NO_DIRTY_UPDATE.
            assert_eq!(
                IDirect3DTexture9::GetSurfaceLevel(ctx, dxt_src, 2, OUT),
                S_OK
            );
            let dxt_s2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, dxt_s2, LOCKED, 0, D3DLOCK_NO_DIRTY_UPDATE),
                S_OK
            );
            let [_p, bits]: [u32; 2] = ctx.memory.read(LOCKED);
            ctx.memory.write::<u64>(bits, 0xdead_beef_cafe_babe);
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, dxt_s2), S_OK);
            ctx.memory.write(RECT, [4i32, 4, 12, 12]);
            assert_eq!(IDirect3DTexture9::AddDirtyRect(ctx, dxt_src, RECT), S_OK);
            assert_eq!(
                IDirect3DDevice9::UpdateTexture(ctx, dev, dxt_src, dxt_dst),
                S_OK
            );
            assert_eq!(
                IDirect3DTexture9::GetSurfaceLevel(ctx, dxt_dst, 2, OUT),
                S_OK
            );
            let dxt_d2 = ctx.memory.read::<u32>(OUT);
            let dxt_d2_data = lock().objects.get(&dxt_d2).unwrap().data;
            assert_eq!(ctx.memory.read::<u64>(dxt_d2_data), 0xdead_beef_cafe_babe);

            // 4. R20: an ordinary write LockRect on level 0 (both full-surface and sub-rect)
            // must mark lower mip levels dirty so UpdateTexture copies mips written earlier
            // with D3DLOCK_NO_DIRTY_UPDATE.
            for lvl in 1..3u32 {
                let dim = 16 >> lvl;
                fill_surface_u32(
                    ctx,
                    src_levels[lvl as usize],
                    dim,
                    dim,
                    0x3333_0000 + lvl,
                    D3DLOCK_NO_DIRTY_UPDATE,
                );
            }
            // Sub-rect lock on level 0 [8, 8, 16, 16] -> level 1 [4..8, 4..8], level 2 [2..4, 2..4].
            ctx.memory.write(RECT, [8i32, 8, 16, 16]);
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, src_levels[0], LOCKED, RECT, 0),
                S_OK
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, src_levels[0]), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 4, 4), 0x3333_0001);
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 2, 2), 0x3333_0002);
            assert_ne!(read_surface_pixel(ctx, dst_levels[1], 0, 0), 0x3333_0001);

            // Full-surface write lock on level 0 marks all of lower mips dirty.
            fill_surface_u32(
                ctx,
                src_levels[1],
                8,
                8,
                0x4444_0001,
                D3DLOCK_NO_DIRTY_UPDATE,
            );
            fill_surface_u32(
                ctx,
                src_levels[2],
                4,
                4,
                0x4444_0002,
                D3DLOCK_NO_DIRTY_UPDATE,
            );
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, src_levels[0], LOCKED, 0, 0),
                S_OK
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(ctx, src_levels[0]), S_OK);
            assert_eq!(IDirect3DDevice9::UpdateTexture(ctx, dev, src, dst), S_OK);
            assert_eq!(read_surface_pixel(ctx, dst_levels[1], 0, 0), 0x4444_0001);
            assert_eq!(read_surface_pixel(ctx, dst_levels[2], 0, 0), 0x4444_0002);
        },
    );
}
