//! A Z-buffer Direct3D drew into reads back through Lock (Wine: wined3d_texture_load_location
//! to SYSMEM; dlls/ddraw/tests/ddraw2.c test_depth_readback, whose tolerance this uses:
//! (0.5 * 0.9 / 640) * z_mask). A transformed vertex's sz is its depth.
// provenance: clean (expected values from Direct3D's TL vertex depth and Wine's test tolerance)

use super::*;

fn depth_at(ctx: &mut Context, z: u32, x: u32, y: u32, bytes: u32) -> u32 {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    // DDLOCK_WAIT | DDLOCK_READONLY
    assert_eq!(
        IDirectDrawSurface::Lock(ctx, z, 0, DESC, 0x1 | 0x10, 0) as u32,
        0
    );
    let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
    let at = bits + y * pitch + bytes * x;
    let v = if bytes == 2 {
        ctx.memory.read::<u16>(at) as u32
    } else {
        ctx.memory.read::<u32>(at)
    };
    IDirectDrawSurface::Unlock(ctx, z, 0);
    v
}

#[test]
fn drawn_depth_reads_back() {
    in_own_process(concat!(module_path!(), "::drawn_depth_reads_back"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        DirectDrawCreate(ctx, 0, OUT, 0);
        let dd = r32(ctx, OUT);
        IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
        for (zbits, mask, bytes) in [(16u32, 0xffffu32, 2u32), (24, 0xff_ffff, 4)] {
            let z = make_surface(ctx, dd, ZBUFFER | VIDEOMEMORY, 64, 64, zbits);
            let (dev, _rt, vp) = bridge_device(ctx, dd, Some(z));
            IDirect3DDevice2::SetRenderState(ctx, dev, 7, 1); // ZENABLE
            IDirect3DDevice2::SetRenderState(ctx, dev, 14, 1); // ZWRITEENABLE
            for (i, v) in [0u32, 0, 64, 64].iter().enumerate() {
                w32(ctx, RECT + 4 * i as u32, *v);
            }
            // D3DCLEAR_TARGET | D3DCLEAR_ZBUFFER: depth 1.0.
            IDirect3DViewport3::Clear(ctx, vp, 1, RECT, 3);
            put_verts(ctx, VERTS, &tl_verts()); // (0,0) (60,0) (0,60) at sz 0.5
            IDirect3DDevice2::BeginScene(ctx, dev);
            assert_eq!(
                IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 3, VERTS, 3, 0),
                0
            );
            IDirect3DDevice2::EndScene(ctx, dev);
            let max_diff = ((0.5f64 * 0.9 / 640.0) * f64::from(mask)) as i64;
            for (x, y, want) in [(5, 5, 0.5f64), (62, 62, 1.0)] {
                let got = depth_at(ctx, z, x, y, bytes) & mask;
                let expected = (want * f64::from(mask)) as i64;
                assert!(
                    (i64::from(got) - expected).abs() <= max_diff,
                    "{zbits}-bit Z at ({x}, {y}): {got:#x}, expected {expected:#x} +/- {max_diff}"
                );
            }
            IDirect3DDevice2::Release(ctx, dev);
        }
    });
}
