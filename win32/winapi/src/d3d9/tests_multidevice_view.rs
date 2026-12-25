//! C30: viewport, scissor rect, and depth-stencil surface must be tracked per device so setting
//! render target 0, viewport, scissor, or depth stencil on one device does not clobber another
//! live device (and d3d8::SetViewport validates against the calling device's RT0).

use super::*;
use crate::test_util::{context_with, in_own_process};

const PP: u32 = 0x2000;
const OUT: u32 = 0x5000;
const VP: u32 = 0x5040;
const SC: u32 = 0x5080;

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
    }
    ctx
}

fn create_dev(ctx: &mut Context, d3d: u32, w: u32, h: u32) -> u32 {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10]) =
        (w, h, D3DFMT_X8R8G8B8, 1, 1, 1, 1, format::fmt::D24S8);
    ctx.memory.write(PP, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x100, 0x40, PP, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn two_devices_keep_separate_viewport_scissor_and_depth_stencil() {
    in_own_process(
        concat!(
            module_path!(),
            "::two_devices_keep_separate_viewport_scissor_and_depth_stencil"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d3d = Direct3DCreate9(ctx, 32);

            let dev1 = create_dev(ctx, d3d, 640, 480);
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev1,
                    32,
                    24,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let rt1 = ctx.memory.read::<u32>(OUT);
            let dev2 = create_dev(ctx, d3d, 128, 128);

            // dev1 still has its own initial 640x480 viewport, scissor, and depth stencil.
            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev1, VP), S_OK);
            let vp1: [u32; 6] = ctx.memory.read(VP);
            assert_eq!(&vp1[..4], &[0, 0, 640, 480]);

            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev1, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 640, 480]);

            assert_eq!(
                IDirect3DDevice9::GetDepthStencilSurface(ctx, dev1, OUT),
                S_OK
            );
            let ds1 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::GetDepthStencilSurface(ctx, dev2, OUT),
                S_OK
            );
            let ds2 = ctx.memory.read::<u32>(OUT);
            assert_ne!(ds1, 0);
            assert_ne!(ds2, 0);
            assert_ne!(ds1, ds2);

            // Setting RT0 on dev1 to a 32x24 surface must update dev1's viewport/scissor
            // without disturbing dev2's 128x128 viewport/scissor.
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev1, 0, rt1), S_OK);

            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev1, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[0, 0, 32, 24]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev1, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 32, 24]);

            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev2, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[0, 0, 128, 128]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev2, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 128, 128]);

            // Custom SetViewport / SetScissorRect / SetDepthStencilSurface on dev1 must not
            // affect dev2.
            ctx.memory
                .write(VP, [1u32, 2, 10, 12, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(IDirect3DDevice9::SetViewport(ctx, dev1, VP), S_OK);
            ctx.memory.write(SC, [3i32, 4, 20, 22]);
            assert_eq!(IDirect3DDevice9::SetScissorRect(ctx, dev1, SC), S_OK);
            assert_eq!(IDirect3DDevice9::SetDepthStencilSurface(ctx, dev1, 0), S_OK);

            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev2, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[0, 0, 128, 128]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev2, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 128, 128]);
            assert_eq!(
                IDirect3DDevice9::GetDepthStencilSurface(ctx, dev2, OUT),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), ds2);

            // d3d8::SetViewport on dev1 must validate against dev1's 32x24 RT0 (refusing a
            // 100x100 viewport that fits dev2's 128x128 RT0).
            ctx.memory
                .write(VP, [0u32, 0, 100, 100, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(
                crate::d3d8::IDirect3DDevice8::SetViewport(ctx, dev1, VP),
                D3DERR_INVALIDCALL
            );
            ctx.memory
                .write(VP, [0u32, 0, 32, 24, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(
                crate::d3d8::IDirect3DDevice8::SetViewport(ctx, dev1, VP),
                S_OK
            );
        },
    );
}
