//! d3d8's multisampled render targets and depth stencils (moved out of edge_tests): refused with
//! D3DERR_NOTAVAILABLE, where d3d9 maps the same refusal to D3DERR_INVALIDCALL, and logged.
// provenance-default: wine-informed (Wine 12.0-rc1 dlls/d3d8/device.c, dlls/d3d8/tests/device.c cites)

use super::edge_tests::{device, setup};
use super::*;
use crate::test_util::in_own_process;

const OUT: u32 = 0x5000;
const D3DFMT_D24S8: u32 = 75;

/// A multisampled render target or depth stencil is D3DERR_NOTAVAILABLE in d3d8 (d3d9 maps the
/// same refusal to D3DERR_INVALIDCALL), the out pointer set to NULL first, as no multisample type
/// is reported available. Wine 12.0-rc1: d3d8/tests/device.c test_invalid_multisample (lines
/// 996, 1011: CheckDeviceMultiSampleType fails, so CreateRenderTarget is D3DERR_NOTAVAILABLE);
/// d3d8/device.c d3d8_device_CreateRenderTarget/CreateDepthStencilSurface write *surface = NULL
/// and return d3d8_device_create_surface's wined3d_texture_create hr unmapped. Each refusal is
/// logged with faked!: Wine on GL would make the surface.
#[test]
fn multisample_surfaces_not_available() {
    in_own_process(
        concat!(module_path!(), "::multisample_surfaces_not_available"),
        || {
            let mut ctx = setup();
            let (d3d, dev) = device(&mut ctx);
            let logged = |what: &str| {
                crate::faked::snapshot()
                    .iter()
                    .any(|f| f.1 == "d3d8" && f.2.starts_with(what) && f.3 > 0)
            };
            assert!(!logged(
                "IDirect3DDevice8::CreateRenderTarget: multisampled"
            ));
            assert!(!logged(
                "IDirect3DDevice8::CreateDepthStencilSurface: multisampled"
            ));
            for samples in [2, 15] {
                assert_ne!(
                    IDirect3D8::CheckDeviceMultiSampleType(
                        &mut ctx,
                        d3d,
                        0,
                        1,
                        D3DFMT_X8R8G8B8,
                        1,
                        samples
                    ),
                    S_OK
                );
                ctx.memory.write::<u32>(OUT, 0xdead);
                assert_eq!(
                    IDirect3DDevice8::CreateRenderTarget(
                        &mut ctx,
                        dev,
                        128,
                        128,
                        D3DFMT_X8R8G8B8,
                        samples,
                        0,
                        OUT
                    ),
                    d3d9::D3DERR_NOTAVAILABLE
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
                ctx.memory.write::<u32>(OUT, 0xdead);
                assert_eq!(
                    IDirect3DDevice8::CreateDepthStencilSurface(
                        &mut ctx,
                        dev,
                        128,
                        128,
                        D3DFMT_D24S8,
                        samples,
                        OUT
                    ),
                    d3d9::D3DERR_NOTAVAILABLE
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            }
            assert!(logged("IDirect3DDevice8::CreateRenderTarget: multisampled"));
            assert!(logged(
                "IDirect3DDevice8::CreateDepthStencilSurface: multisampled"
            ));
        },
    );
}
