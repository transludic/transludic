//! d3d8 resources AddRef/Release their parent IDirect3DDevice8 while shaders/stateblocks do not.

use super::edge_tests::{device, setup};
use super::*;
use crate::d3d9;
use crate::test_util::in_own_process;

const OUT: u32 = 0x5000;
const OUT2: u32 = 0x5010;

fn refcount(ctx: &mut Context, dev: u32) -> u32 {
    IDirect3DDevice8::AddRef(ctx, dev);
    IDirect3DDevice8::Release(ctx, dev)
}

#[test]
fn d3d8_resources_refcount_parent_device() {
    in_own_process(
        concat!(module_path!(), "::d3d8_resources_refcount_parent_device"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (d3d, dev) = device(ctx);
            assert_eq!(refcount(ctx, dev), 1);

            // Implicit render target / back buffer: AddRef 0->1 increments device, Release 1->0 decrements.
            assert_eq!(IDirect3DDevice8::GetRenderTarget(ctx, dev, OUT), S_OK);
            let rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(refcount(ctx, dev), 2);
            assert_eq!(IDirect3DSurface8::AddRef(ctx, rt), 2);
            assert_eq!(refcount(ctx, dev), 2);
            assert_eq!(IDirect3DSurface8::Release(ctx, rt), 1);
            assert_eq!(refcount(ctx, dev), 2);
            assert_eq!(IDirect3DSurface8::Release(ctx, rt), 0);
            assert_eq!(refcount(ctx, dev), 1);

            // Vertex buffer and texture each hold 1 device ref; surface level shares texture ref.
            assert_eq!(
                IDirect3DDevice8::CreateVertexBuffer(ctx, dev, 64, 0, 0x2, 0, OUT),
                S_OK
            );
            let vb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refcount(ctx, dev), 2);

            assert_eq!(
                IDirect3DDevice8::CreateTexture(ctx, dev, 16, 16, 2, 0, 22, 0, OUT),
                S_OK
            );
            let tex = ctx.memory.read::<u32>(OUT);
            assert_eq!(refcount(ctx, dev), 3);

            assert_eq!(IDirect3DTexture8::GetSurfaceLevel(ctx, tex, 0, OUT2), S_OK);
            let lvl = ctx.memory.read::<u32>(OUT2);
            assert_eq!(refcount(ctx, dev), 3);
            assert_eq!(IDirect3DSurface8::Release(ctx, lvl), 1);
            assert_eq!(refcount(ctx, dev), 3);

            // State blocks are DWORD handles and must NOT change device refcount.
            assert_eq!(IDirect3DDevice8::CreateStateBlock(ctx, dev, 1, OUT), S_OK);
            let sb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refcount(ctx, dev), 3);

            // Releasing the device while resources remain keeps device alive (refcount > 0).
            assert_eq!(IDirect3DDevice8::Release(ctx, dev), 2);
            // Deleting the state block still works while the device is alive.
            assert_eq!(IDirect3DDevice8::DeleteStateBlock(ctx, dev, sb), S_OK);

            // Releasing VB drops device to 1, releasing texture destroys device and releases IDirect3D8.
            assert_eq!(IDirect3DVertexBuffer8::Release(ctx, vb), 0);
            assert_eq!(refcount(ctx, dev), 1);
            assert_eq!(IDirect3DTexture8::Release(ctx, tex), 0);
            assert!(!d3d9::lock().objects.contains_key(&dev));
            assert_eq!(IDirect3D8::Release(ctx, d3d), 0);
        },
    );
}
