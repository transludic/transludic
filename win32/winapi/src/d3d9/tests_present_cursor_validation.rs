//! Swapchain present parameters normalization, windowed 0x0 client-rect sizing,
//! CheckDepthStencilMatch, SetCursorProperties validation, and GetSwapChain clearing.
//! Wine: dlls/d3d9/tests/device.c, dlls/d3d8/tests/device.c.

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;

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

#[test]
fn present_params_cursor_and_depth_stencil_match() {
    in_own_process(
        concat!(
            module_path!(),
            "::present_params_cursor_and_depth_stencil_match"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let host = crate::user32::create_host_window("t", 200, 150).to_raw();
            let d3d = Direct3DCreate9(ctx, 32);

            // CheckDepthStencilMatch rejects D3DFMT_D32 (71) and accepts D24S8 (75).
            assert_eq!(
                IDirect3D9::CheckDepthStencilMatch(
                    ctx,
                    d3d,
                    0,
                    1,
                    D3DFMT_X8R8G8B8,
                    D3DFMT_A8R8G8B8,
                    format::fmt::D32
                ),
                D3DERR_NOTAVAILABLE
            );
            assert_eq!(
                IDirect3D9::CheckDepthStencilMatch(
                    ctx,
                    d3d,
                    0,
                    1,
                    D3DFMT_X8R8G8B8,
                    D3DFMT_A8R8G8B8,
                    D3DFMT_D24S8
                ),
                S_OK
            );

            // Invalid SwapEffect (0, 4) and invalid PresentationInterval (3) rejected.
            let mut pp = [0u32; 14];
            (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (200, 150, D3DFMT_X8R8G8B8, 1, 0, 1);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
                D3DERR_INVALIDCALL
            );
            pp[6] = 4; // D3DSWAPEFFECT_OVERLAY (Ex only)
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
                D3DERR_INVALIDCALL
            );
            pp[6] = 1;
            pp[13] = 3; // invalid PresentationInterval
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
                D3DERR_INVALIDCALL
            );

            // Windowed 0x0 with BackBufferCount = 0 and hDeviceWindow = NULL.
            let mut pp = [0u32; 14];
            (pp[6], pp[8]) = (1, 1); // DISCARD, Windowed
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
                S_OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            let written: [u32; 14] = ctx.memory.read(A);
            assert_eq!(
                (written[0], written[1], written[3], written[7]),
                (200, 150, 1, 0)
            );

            // GetSwapChain(1) clears *pSwapChain = 0.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::GetSwapChain(ctx, dev, 1, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            // GetPresentParameters fills in hDeviceWindow from focus window.
            assert_eq!(IDirect3DDevice9::GetSwapChain(ctx, dev, 0, OUT), S_OK);
            let sc = ctx.memory.read::<u32>(OUT);
            ctx.memory.write(A, [0u32; 14]);
            assert_eq!(IDirect3DSwapChain9::GetPresentParameters(ctx, sc, A), S_OK);
            let got: [u32; 14] = ctx.memory.read(A);
            assert_eq!((got[0], got[1], got[3], got[7]), (200, 150, 1, host));
            IDirect3DSwapChain9::Release(ctx, sc);

            // CreateAdditionalSwapChain with BackBufferCount = 0 normalizes to 1 and uses
            // client rect for 0x0; BackBufferCount = 2 provides 2 back buffers.
            let mut pp2 = [0u32; 14];
            (pp2[2], pp2[6], pp2[8]) = (D3DFMT_A8R8G8B8, 1, 1);
            ctx.memory.write(A, pp2);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(ctx, dev, A, OUT),
                S_OK
            );
            let sc1 = ctx.memory.read::<u32>(OUT);
            let w1: [u32; 14] = ctx.memory.read(A);
            assert_eq!((w1[0], w1[1], w1[3], w1[7]), (200, 150, 1, 0));
            ctx.memory.write(A, [0u32; 14]);
            assert_eq!(IDirect3DSwapChain9::GetPresentParameters(ctx, sc1, A), S_OK);
            assert_eq!(ctx.memory.read::<[u32; 14]>(A)[7], host);
            IDirect3DSwapChain9::Release(ctx, sc1);

            let mut pp3 = [0u32; 14];
            (pp3[2], pp3[3], pp3[6], pp3[8]) = (D3DFMT_A8R8G8B8, 2, 1, 1);
            ctx.memory.write(A, pp3);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(ctx, dev, A, OUT),
                S_OK
            );
            let sc2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(ctx, sc2, 1, 0, OUT),
                S_OK
            );
            let bb1 = ctx.memory.read::<u32>(OUT);
            IDirect3DSurface9::Release(ctx, bb1);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(ctx, sc2, 2, 0, OUT),
                D3DERR_INVALIDCALL
            );
            IDirect3DSwapChain9::Release(ctx, sc2);

            // SetCursorProperties requires power-of-two dimensions <= desktop mode.
            for (w, h, want) in [
                (32u32, 32u32, S_OK),
                (30, 32, D3DERR_INVALIDCALL),
                (2048, 32, D3DERR_INVALIDCALL),
                (32, 2048, D3DERR_INVALIDCALL),
            ] {
                assert_eq!(
                    IDirect3DDevice9::CreateOffscreenPlainSurface(
                        ctx,
                        dev,
                        w,
                        h,
                        D3DFMT_A8R8G8B8,
                        D3DPOOL_DEFAULT,
                        OUT,
                        0
                    ),
                    S_OK
                );
                let cur = ctx.memory.read::<u32>(OUT);
                assert_eq!(
                    IDirect3DDevice9::SetCursorProperties(ctx, dev, 0, 0, cur),
                    want,
                    "cursor {w}x{h}"
                );
                IDirect3DSurface9::Release(ctx, cur);
            }

            assert_eq!(IDirect3DDevice9::Release(ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}
