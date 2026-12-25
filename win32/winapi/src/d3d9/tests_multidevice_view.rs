//! S2+S6: single-device path runs main's global state without per-device overhead; creating a
//! second live device logs a `faked!` notice that multiple live devices share global state.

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
        IDirect3DStateBlock9::VTABLE = ret;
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

fn has_multidevice_faked() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(_, area, what, count)| {
            *area == "d3d9" && *count > 0 && what.contains("multiple live devices share")
        })
}

#[test]
fn second_live_device_logs_shared_state_faked() {
    in_own_process(
        concat!(
            module_path!(),
            "::second_live_device_logs_shared_state_faked"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d3d = Direct3DCreate9(ctx, 32);

            let dev1 = create_dev(ctx, d3d, 640, 480);
            assert!(
                !has_multidevice_faked(),
                "a single device must not log the multiple-live-devices faked! notice"
            );

            let dev2 = create_dev(ctx, d3d, 128, 128);
            assert!(
                has_multidevice_faked(),
                "creating a second live device must log the multiple-live-devices faked! notice"
            );

            assert_eq!(IDirect3DDevice9::Release(ctx, dev2), 0);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev1), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}

#[test]
fn single_device_viewport_scissor_rt_reset_and_stateblock() {
    in_own_process(
        concat!(
            module_path!(),
            "::single_device_viewport_scissor_rt_reset_and_stateblock"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d3d = Direct3DCreate9(ctx, 32);
            let dev = create_dev(ctx, d3d, 640, 480);

            // Initial viewport, scissor rect, and auto depth-stencil surface.
            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[0, 0, 640, 480]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 640, 480]);
            assert_eq!(
                IDirect3DDevice9::GetDepthStencilSurface(ctx, dev, OUT),
                S_OK
            );
            let ds = ctx.memory.read::<u32>(OUT);
            assert_ne!(ds, 0);

            // SetRenderTarget(0, rt) resets viewport and scissor to the new RT's dimensions.
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev,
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
            let rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, rt), S_OK);
            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[0, 0, 32, 24]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [0, 0, 32, 24]);

            // Custom viewport and scissor rect round-trip, and d3d8::SetViewport validates
            // against RT0 dimensions.
            ctx.memory
                .write(VP, [0u32, 0, 100, 100, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(
                crate::d3d8::IDirect3DDevice8::SetViewport(ctx, dev, VP),
                D3DERR_INVALIDCALL
            );
            ctx.memory
                .write(VP, [2u32, 3, 28, 20, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(IDirect3DDevice9::SetViewport(ctx, dev, VP), S_OK);
            ctx.memory.write(SC, [3i32, 4, 20, 22]);
            assert_eq!(IDirect3DDevice9::SetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[2, 3, 28, 20]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [3, 4, 20, 22]);

            // StateBlock captures viewport and scissor and Apply restores both.
            assert_eq!(
                IDirect3DDevice9::CreateStateBlock(ctx, dev, stateblock::D3DSBT_ALL, OUT),
                S_OK
            );
            let sb = ctx.memory.read::<u32>(OUT);
            ctx.memory
                .write(VP, [0u32, 0, 16, 16, 0f32.to_bits(), 1f32.to_bits()]);
            assert_eq!(IDirect3DDevice9::SetViewport(ctx, dev, VP), S_OK);
            ctx.memory.write(SC, [0i32, 0, 16, 16]);
            assert_eq!(IDirect3DDevice9::SetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(IDirect3DStateBlock9::Apply(ctx, sb), S_OK);
            assert_eq!(IDirect3DDevice9::GetViewport(ctx, dev, VP), S_OK);
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[2, 3, 28, 20]);
            assert_eq!(
                crate::d3d8::IDirect3DDevice8::GetViewport(ctx, dev, VP),
                S_OK
            );
            assert_eq!(&ctx.memory.read::<[u32; 6]>(VP)[..4], &[2, 3, 28, 20]);
            assert_eq!(IDirect3DDevice9::GetScissorRect(ctx, dev, SC), S_OK);
            assert_eq!(ctx.memory.read::<[i32; 4]>(SC), [3, 4, 20, 22]);

            IDirect3DStateBlock9::Release(ctx, sb);
            IDirect3DSurface9::Release(ctx, rt);
            IDirect3DSurface9::Release(ctx, ds);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}
