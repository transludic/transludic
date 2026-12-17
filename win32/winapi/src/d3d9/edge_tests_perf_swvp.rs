//! Functions Crysis needs that Wine's d3d9 tests don't call (api-needed 2026-12-16): D3DPERF_*,
//! Get/SetSoftwareVertexProcessing, Get/SetNPatchMode, GetNumberOfSwapChains. With no Wine
//! check to port, the expected values are Wine's implementation's (the reference when no
//! Microsoft one is at hand): dlls/d3d9/d3d9_main.c D3DPERF_* (no profiler attached), and
//! dlls/d3d9/device.c with dlls/wined3d/device.c for the device methods.

use super::*;
use crate::test_util::{context, in_own_process};

/// D3DPERF_BeginEvent returns the nesting level before the call, EndEvent the one after; the
/// status is 0 and QueryRepeatFrame FALSE; markers, regions and options are accepted.
#[test]
fn perf_markers() {
    in_own_process(concat!(module_path!(), "::perf_markers"), || {
        let mut ctx = context();
        assert_eq!(D3DPERF_BeginEvent(&mut ctx, 0xff00_ff00, 0), 0);
        assert_eq!(D3DPERF_BeginEvent(&mut ctx, 0xff00_ff00, 0), 1);
        assert_eq!(D3DPERF_EndEvent(&mut ctx), 1);
        assert_eq!(D3DPERF_EndEvent(&mut ctx), 0);
        // Unbalanced: Wine's counter goes negative.
        assert_eq!(D3DPERF_EndEvent(&mut ctx), -1);
        assert_eq!(D3DPERF_GetStatus(&mut ctx), 0);
        assert_eq!(D3DPERF_QueryRepeatFrame(&mut ctx), 0);
        D3DPERF_SetMarker(&mut ctx, 0, 0);
        D3DPERF_SetRegion(&mut ctx, 0, 0);
        D3DPERF_SetOptions(&mut ctx, 1);
    });
}

/// GetSoftwareVertexProcessing returns what SetSoftwareVertexProcessing stored (FALSE before
/// any call); SetNPatchMode succeeds and GetNPatchMode is always 0.0 (Wine's stubs);
/// GetNumberOfSwapChains counts the implicit swap chain.
#[test]
fn device_settings() {
    in_own_process(concat!(module_path!(), "::device_settings"), || {
        let mut ctx = context();
        assert_eq!(
            IDirect3DDevice9::GetSoftwareVertexProcessing(&mut ctx, 0),
            0
        );
        assert_eq!(
            IDirect3DDevice9::SetSoftwareVertexProcessing(&mut ctx, 0, 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::GetSoftwareVertexProcessing(&mut ctx, 0),
            1
        );
        assert_eq!(
            IDirect3DDevice9::SetSoftwareVertexProcessing(&mut ctx, 0, 0),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::GetSoftwareVertexProcessing(&mut ctx, 0),
            0
        );

        assert_eq!(IDirect3DDevice9::SetNPatchMode(&mut ctx, 0, 4.0), S_OK);
        assert_eq!(IDirect3DDevice9::GetNPatchMode(&mut ctx, 0), 0.0);
        assert_eq!(IDirect3DDevice9::SetNPatchMode(&mut ctx, 0, 0.0), S_OK);

        assert_eq!(IDirect3DDevice9::GetNumberOfSwapChains(&mut ctx, 0), 1);
    });
}
