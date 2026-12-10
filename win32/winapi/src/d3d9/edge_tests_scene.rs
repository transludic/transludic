//! IDirect3DDevice9's scene and clear checks and IDirect3D9::CheckDeviceMultiSampleType's
//! argument checks, as the wtrace lane recorded Civilization IV: Beyond the Sword's calls under
//! Wine 12 (issues 0828, 0829) and Wine's wined3d has them.
// provenance: wine-informed dlls/wined3d/device.c wined3d_device_begin_scene

use super::*;
use crate::test_util::{context, in_own_process};

/// EndScene without a BeginScene, and a second BeginScene, are D3DERR_INVALIDCALL; a Reset
/// ends the scene (wined3d_device_begin_scene, _end_scene, _reset).
#[test]
fn scene_pairs_as_wine() {
    in_own_process(concat!(module_path!(), "::scene_pairs_as_wine"), || {
        let mut ctx = context();
        let c = &mut ctx;
        assert_eq!(IDirect3DDevice9::EndScene(c, 0), D3DERR_INVALIDCALL);
        assert_eq!(IDirect3DDevice9::BeginScene(c, 0), S_OK);
        assert_eq!(IDirect3DDevice9::BeginScene(c, 0), D3DERR_INVALIDCALL);
        assert_eq!(IDirect3DDevice9::EndScene(c, 0), S_OK);
        assert_eq!(IDirect3DDevice9::EndScene(c, 0), D3DERR_INVALIDCALL);
        assert_eq!(IDirect3DDevice9::BeginScene(c, 0), S_OK);
        reset_states(&mut lock(), false, 640, 480);
        assert_eq!(IDirect3DDevice9::EndScene(c, 0), D3DERR_INVALIDCALL);
    });
}

/// Clear on a device with no depth-stencil (the oracle's: no EnableAutoDepthStencil): asking
/// for the z-buffer or stencil is D3DERR_INVALIDCALL (flags 6 and 7 as Civ IV passes them);
/// rects with a zero count are D3D_OK, clearing nothing (wined3d_device_clear).
// provenance: wine-informed dlls/wined3d/device.c wined3d_device_clear
#[test]
fn clear_without_depth_stencil_as_wine() {
    in_own_process(
        concat!(module_path!(), "::clear_without_depth_stencil_as_wine"),
        || {
            let mut ctx = context();
            let c = &mut ctx;
            let rect = 0x2000;
            for i in 0..4 {
                c.memory.write::<u32>(rect + 4 * i, [0, 0, 8, 8][i as usize]);
            }
            assert_eq!(lock().depth_stencil, 0);
            for flags in [2, 4, 6, 7] {
                assert_eq!(
                    IDirect3DDevice9::Clear(c, 0, 1, rect, flags, 0, 1.0, 0),
                    D3DERR_INVALIDCALL,
                    "flags {flags}"
                );
            }
            assert_eq!(IDirect3DDevice9::Clear(c, 0, 0, rect, 7, 0, 1.0, 0), S_OK);
        },
    );
}

/// CheckDeviceMultiSampleType's argument checks (d3d9_CheckDeviceMultiSampleType,
/// wined3d_check_device_multisample_type): a second adapter, a type past 16 samples or
/// D3DFMT_UNKNOWN is D3DERR_INVALIDCALL. D3DMULTISAMPLE_NONE is D3D_OK with one quality level.
/// Other types: Wine answers D3D_OK for those its GL driver resolves (issue 0828); this device
/// has none, D3DERR_NOTAVAILABLE with *levels 1, as Wine's own answer for an unsupported type.
// provenance: wine-informed dlls/d3d9/directx.c d3d9_CheckDeviceMultiSampleType
#[test]
fn multisample_type_checks_as_wine() {
    in_own_process(
        concat!(module_path!(), "::multisample_type_checks_as_wine"),
        || {
            let mut ctx = context();
            let c = &mut ctx;
            let levels = 0x2000;
            let f = IDirect3D9::CheckDeviceMultiSampleType;
            const X8R8G8B8: u32 = 22;
            assert_eq!(f(c, 0, 1, 1, X8R8G8B8, 1, 0, 0), D3DERR_INVALIDCALL);
            assert_eq!(f(c, 0, 0, 1, X8R8G8B8, 1, 17, 0), D3DERR_INVALIDCALL);
            assert_eq!(f(c, 0, 0, 1, 0, 1, 0, 0), D3DERR_INVALIDCALL);
            c.memory.write::<u32>(levels, 0xdead);
            assert_eq!(f(c, 0, 0, 1, X8R8G8B8, 1, 0, levels), S_OK);
            assert_eq!(c.memory.read::<u32>(levels), 1);
            c.memory.write::<u32>(levels, 0xdead);
            assert_eq!(f(c, 0, 0, 1, 0x46, 1, 4, levels), D3DERR_NOTAVAILABLE);
            assert_eq!(c.memory.read::<u32>(levels), 1);
        },
    );
}
