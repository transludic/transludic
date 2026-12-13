//! Direct3D immediate mode's colour key through a real draw (issue 1623).

use super::*;

/// D3DRENDERSTATE_COLORKEYENABLE with a stage-0 texture that has a source colour key: the keyed
/// texels aren't drawn (ddraw1.c / ddraw2.c test_colorkey_precision; Wine: the shader's
/// colour-key test, issue 1623). A 64x64 R5G6B5 texture, left half the key (red), right half
/// green, drawn 1:1 over a black target: the left half stays black. Without COLORKEYENABLE the
/// red is drawn, and the key doesn't outlive its draw (State::color_key is per draw).
#[test]
fn colour_keyed_texels_are_not_drawn() {
    in_own_process(
        concat!(module_path!(), "::colour_keyed_texels_are_not_drawn"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            let (dev, rt, vp) = bridge_device(ctx, dd, None);
            let tex = make_surface(ctx, dd, TEXTURE | VIDEOMEMORY, 64, 64, 0);
            fill(ctx, DESC, 108, 0);
            w32(ctx, DESC, 108);
            assert_eq!(IDirectDrawSurface::Lock(ctx, tex, 0, DESC, 1, 0) as u32, 0);
            let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
            for y in 0..64 {
                for x in 0..64u32 {
                    let c: u16 = if x < 32 { 0xf800 } else { 0x07e0 };
                    ctx.memory.write::<u16>(bits + y * pitch + 2 * x, c);
                }
            }
            IDirectDrawSurface::Unlock(ctx, tex, 0);
            w32(ctx, MISC, 0xf800);
            w32(ctx, MISC + 4, 0xf800);
            assert_eq!(
                IDirectDrawSurface::SetColorKey(ctx, tex, 0x8, MISC) as u32,
                0
            ); // DDCKEY_SRCBLT
            let iid = set_iid(ctx, "IID_IDirect3DTexture2");
            assert_eq!(
                IDirectDrawSurface::QueryInterface(ctx, tex, iid, OUT) as u32,
                0
            );
            let t2 = r32(ctx, OUT);
            assert_eq!(IDirect3DTexture2::GetHandle(ctx, t2, dev, OUT), 0);
            let handle = r32(ctx, OUT);
            IDirect3DDevice2::SetRenderState(ctx, dev, 7, 0); // ZENABLE
            IDirect3DDevice2::SetRenderState(ctx, dev, 1, handle); // TEXTUREHANDLE
            let draw = |ctx: &mut Context, keyed: u32| -> (u16, u16) {
                IDirect3DDevice2::SetRenderState(ctx, dev, 41, keyed); // COLORKEYENABLE
                clear_rt(ctx, vp);
                let q = [
                    [
                        f(0.0),
                        f(0.0),
                        f(0.5),
                        f(1.0),
                        0xffff_ffff,
                        0,
                        f(0.0),
                        f(0.0),
                    ],
                    [
                        f(64.0),
                        f(0.0),
                        f(0.5),
                        f(1.0),
                        0xffff_ffff,
                        0,
                        f(1.0),
                        f(0.0),
                    ],
                    [
                        f(0.0),
                        f(64.0),
                        f(0.5),
                        f(1.0),
                        0xffff_ffff,
                        0,
                        f(0.0),
                        f(1.0),
                    ],
                    [
                        f(64.0),
                        f(64.0),
                        f(0.5),
                        f(1.0),
                        0xffff_ffff,
                        0,
                        f(1.0),
                        f(1.0),
                    ],
                ];
                put_verts(ctx, VERTS, &q);
                IDirect3DDevice2::BeginScene(ctx, dev);
                // D3DPT_TRIANGLESTRIP, D3DVT_TLVERTEX.
                assert_eq!(
                    IDirect3DDevice2::DrawPrimitive(ctx, dev, 5, 3, VERTS, 4, 0),
                    0
                );
                IDirect3DDevice2::EndScene(ctx, dev);
                assert_eq!(
                    crate::d3d9::lock().color_key,
                    None,
                    "key left after the draw"
                );
                fill(ctx, DESC, 108, 0);
                w32(ctx, DESC, 108);
                assert_eq!(IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 1, 0) as u32, 0);
                let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
                let px = |ctx: &Context, x: u32| ctx.memory.read::<u16>(bits + 32 * pitch + 2 * x);
                let out = (px(ctx, 10), px(ctx, 50));
                IDirectDrawSurface::Unlock(ctx, rt, 0);
                out
            };
            assert_eq!(draw(ctx, 0), (0xf800, 0x07e0), "unkeyed: both halves drawn");
            assert_eq!(draw(ctx, 1), (0, 0x07e0), "keyed: the red half isn't drawn");
        },
    );
}
