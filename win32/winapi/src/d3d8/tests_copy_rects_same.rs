//! C27: IDirect3DDevice8::CopyRects must succeed when src == dst (including overlapping scrolls)
//! while still rejecting an already-locked surface as Windows requires (Wine: d3d8/tests/device.c:8433).
// Wine: dlls/d3d8/device.c d3d8_device_CopyRects

use super::edge_tests::{device, setup};
use super::*;
use crate::d3d9::D3DFMT_A8R8G8B8;
use crate::test_util::in_own_process;

const OUT: u32 = 0x5000;
const LOCKED: u32 = 0x5020;
const RECTS: u32 = 0x5040;
const PTS: u32 = 0x5080;

fn px_val(x: u32, y: u32) -> u32 {
    0xff00_0000 | (y << 8) | x
}

#[test]
fn d3d8_copy_rects_same_surface_and_already_locked() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d8_copy_rects_same_surface_and_already_locked"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(ctx, dev, 8, 8, D3DFMT_A8R8G8B8, OUT),
                S_OK
            );
            let surf = ctx.memory.read::<u32>(OUT);

            // Fill 8x8 surface with unique per-(x,y) pixels.
            assert_eq!(IDirect3DSurface8::LockRect(ctx, surf, LOCKED, 0, 0), S_OK);
            let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
            for y in 0..8u32 {
                for x in 0..8u32 {
                    ctx.memory
                        .write::<u32>(bits + y * pitch + x * 4, px_val(x, y));
                }
            }
            assert_eq!(IDirect3DSurface8::UnlockRect(ctx, surf), S_OK);

            // 1. Non-overlapping self-copy: [0,0,2,2] -> (4,4).
            ctx.memory.write(RECTS, [0i32, 0, 2, 2]);
            ctx.memory.write(PTS, [4i32, 4]);
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, surf, RECTS, 1, surf, PTS),
                S_OK
            );
            assert_eq!(
                ctx.memory.read::<u32>(bits + 4 * pitch + 4 * 4),
                px_val(0, 0)
            );
            assert_eq!(
                ctx.memory.read::<u32>(bits + 5 * pitch + 5 * 4),
                px_val(1, 1)
            );

            // 2. Overlapping downward scroll on same surface: [0,0,4,3] -> (0,1).
            ctx.memory.write(RECTS, [0i32, 0, 4, 3]);
            ctx.memory.write(PTS, [0i32, 1]);
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, surf, RECTS, 1, surf, PTS),
                S_OK
            );
            for y in 0..3u32 {
                for x in 0..4u32 {
                    assert_eq!(
                        ctx.memory.read::<u32>(bits + (y + 1) * pitch + x * 4),
                        px_val(x, y),
                        "downward overlap at ({x},{y})"
                    );
                }
            }

            // 3. Overlapping rightward shift on same row: [0,0,3,1] -> (1,0).
            for x in 0..8u32 {
                ctx.memory.write::<u32>(bits + x * 4, px_val(x, 7));
            }
            ctx.memory.write(RECTS, [0i32, 0, 3, 1]);
            ctx.memory.write(PTS, [1i32, 0]);
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, surf, RECTS, 1, surf, PTS),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(bits + 4), px_val(0, 7));
            assert_eq!(ctx.memory.read::<u32>(bits + 8), px_val(1, 7));
            assert_eq!(ctx.memory.read::<u32>(bits + 12), px_val(2, 7));

            // 4. CopyRects while a surface is already locked by the caller returns
            // D3DERR_INVALIDCALL on Windows (Wine: dlls/d3d8/tests/device.c:8433) and leaves the
            // lock count intact.
            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(ctx, dev, 8, 8, D3DFMT_A8R8G8B8, OUT),
                S_OK
            );
            let dst = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DSurface8::LockRect(ctx, surf, LOCKED, 0, 0), S_OK);
            assert_eq!(d3d9::lock().objects.get(&surf).unwrap().locks, 1);
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, surf, 0, 0, dst, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(d3d9::lock().objects.get(&surf).unwrap().locks, 1);
            assert_eq!(IDirect3DSurface8::UnlockRect(ctx, surf), S_OK);
            assert_eq!(d3d9::lock().objects.get(&surf).unwrap().locks, 0);
        },
    );
}
