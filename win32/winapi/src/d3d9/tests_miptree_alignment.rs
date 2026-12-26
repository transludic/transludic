//! Unit tests for contiguous miptree slab allocation (2D and cube textures) and 16-byte
//! vertex buffer alignment (Wine: `d3d9/tests/device.c` `test_miptree_layout`,
//! `test_vertex_buffer_alignment`; `d3d8/tests/device.c` `test_miptree_layout`).

use super::*;
use crate::test_util::in_own_process;

fn setup() -> (Context, u32) {
    let mut ctx = crate::test_util::context_of(16 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::Heap::new(0x0010_0000, 0x00e0_0000);
    unsafe {
        IDirect3DDevice9::VTABLE = crate::test_util::RET;
        IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
        IDirect3DTexture9::VTABLE = crate::test_util::RET;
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
fn vertex_buffer_lock_is_16_byte_aligned_across_sizes_and_pools() {
    in_own_process(
        concat!(
            module_path!(),
            "::vertex_buffer_lock_is_16_byte_aligned_across_sizes_and_pools"
        ),
        || {
            let (mut ctx, dev) = setup();
            let out_vb = 0x2000u32;
            let out_ptr = 0x2010u32;

            for &size in &[1u32, 3, 4, 8, 12, 16, 20, 32, 64, 128, 257] {
                for &pool in &[0u32, 1, 2] {
                    let hr = IDirect3DDevice9::CreateVertexBuffer(
                        &mut ctx, dev, size, 0, 0, pool, out_vb, 0,
                    );
                    assert_eq!(hr, S_OK, "size={size} pool={pool}");
                    let vb = ctx.memory.read::<u32>(out_vb);
                    assert_eq!(
                        IDirect3DVertexBuffer9::Lock(&mut ctx, vb, 0, 0, out_ptr, 0),
                        S_OK
                    );
                    let ptr = ctx.memory.read::<u32>(out_ptr);
                    assert_ne!(ptr, 0);
                    assert_eq!(
                        ptr & 15,
                        0,
                        "VB start {ptr:#x} not 16-byte aligned (size={size}, pool={pool})"
                    );
                    assert_eq!(IDirect3DVertexBuffer9::Unlock(&mut ctx, vb), S_OK);
                    release(&mut ctx, vb);
                }
            }
            release(&mut ctx, dev);
        },
    );
}

#[test]
fn miptree_2d_and_cube_are_contiguous_with_16_byte_face_alignment() {
    in_own_process(
        concat!(
            module_path!(),
            "::miptree_2d_and_cube_are_contiguous_with_16_byte_face_alignment"
        ),
        || {
            let (mut ctx, dev) = setup();
            let out_tex = 0x2100u32;
            let out_lr = 0x2110u32;
            let base_dim = 257u32;

            for &fmt in &[D3DFMT_A8R8G8B8, format::fmt::A8, format::fmt::L8] {
                for &pool in &[1u32, 2, 3] {
                    // 2D miptree: levels packed back-to-back with no inter-level padding.
                    assert_eq!(
                        IDirect3DDevice9::CreateTexture(
                            &mut ctx, dev, base_dim, base_dim, 0, 0, fmt, pool, out_tex, 0
                        ),
                        S_OK
                    );
                    let tex = ctx.memory.read::<u32>(out_tex);
                    let levels = IDirect3DTexture9::GetLevelCount(&mut ctx, tex);
                    assert_eq!(levels, 9);
                    let mut base = 0u32;
                    let mut offset = 0u32;
                    for i in 0..levels {
                        assert_eq!(
                            IDirect3DTexture9::LockRect(&mut ctx, tex, i, out_lr, 0, 0),
                            S_OK
                        );
                        let [pitch, bits] = ctx.memory.read::<[u32; 2]>(out_lr);
                        if i == 0 {
                            base = bits;
                            assert_eq!(base & 15, 0, "base slab should be 16-byte aligned");
                        } else {
                            assert_eq!(
                                bits,
                                base + offset,
                                "2D fmt={fmt:#x} pool={pool} level={i}"
                            );
                        }
                        offset += (base_dim >> i) * pitch;
                        assert_eq!(IDirect3DTexture9::UnlockRect(&mut ctx, tex, i), S_OK);
                    }
                    release(&mut ctx, tex);

                    // Cube miptree: levels packed per face, faces 16-byte aligned from face 0.
                    assert_eq!(
                        IDirect3DDevice9::CreateCubeTexture(
                            &mut ctx, dev, base_dim, 0, 0, fmt, pool, out_tex, 0
                        ),
                        S_OK
                    );
                    let cube = ctx.memory.read::<u32>(out_tex);
                    let levels = IDirect3DCubeTexture9::GetLevelCount(&mut ctx, cube);
                    assert_eq!(levels, 9);
                    let mut base = 0u32;
                    let mut offset = 0u32;
                    for face in 0..6u32 {
                        for j in 0..levels {
                            assert_eq!(
                                IDirect3DCubeTexture9::LockRect(
                                    &mut ctx, cube, face, j, out_lr, 0, 0
                                ),
                                S_OK
                            );
                            let [pitch, bits] = ctx.memory.read::<[u32; 2]>(out_lr);
                            if face == 0 && j == 0 {
                                base = bits;
                                assert_eq!(base & 15, 0);
                            } else {
                                assert_eq!(
                                    bits,
                                    base + offset,
                                    "cube fmt={fmt:#x} pool={pool} face={face} level={j}"
                                );
                            }
                            offset += (base_dim >> j) * pitch;
                            assert_eq!(
                                IDirect3DCubeTexture9::UnlockRect(&mut ctx, cube, face, j),
                                S_OK
                            );
                        }
                        offset = (offset + 15) & !15;
                    }
                    release(&mut ctx, cube);
                }
            }

            // Locking a non-zero mip level first still places level 0 at the slab base.
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    &mut ctx,
                    dev,
                    32,
                    32,
                    0,
                    0,
                    D3DFMT_A8R8G8B8,
                    1,
                    out_tex,
                    0
                ),
                S_OK
            );
            let tex = ctx.memory.read::<u32>(out_tex);
            assert_eq!(
                IDirect3DTexture9::LockRect(&mut ctx, tex, 2, out_lr, 0, 0),
                S_OK
            );
            let [_, bits2] = ctx.memory.read::<[u32; 2]>(out_lr);
            assert_eq!(IDirect3DTexture9::UnlockRect(&mut ctx, tex, 2), S_OK);
            assert_eq!(
                IDirect3DTexture9::LockRect(&mut ctx, tex, 0, out_lr, 0, 0),
                S_OK
            );
            let [_, bits0] = ctx.memory.read::<[u32; 2]>(out_lr);
            assert_eq!(IDirect3DTexture9::UnlockRect(&mut ctx, tex, 0), S_OK);
            assert_eq!(bits2, bits0 + 32 * 32 * 4 + 16 * 16 * 4);
            release(&mut ctx, tex);
            release(&mut ctx, dev);
        },
    );
}
