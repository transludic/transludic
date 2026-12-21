//! The d3d9 methods we don't implement answer as Wine's do and say so in the faked registry,
//! never silently (issue 1052): clip status (Wine: dlls/wined3d/device.c
//! wined3d_device_[sg]et_clip_status, stubs refusing a null pointer), patches (dlls/d3d9/device.c
//! d3d9_device_DrawRectPatch/DrawTriPatch: D3D_OK), a swap chain's front buffer read-back
//! (dlls/d3d9/swapchain.c d3d9_swapchain_GetFrontBufferData) and ProcessVertices.

use super::*;
use crate::test_util::{context, in_own_process};

fn faked(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|s| s.1 == "d3d9" && s.2.contains(what) && s.3 > 0)
}

#[test]
fn unimplemented_methods_answer_as_wine_and_are_flagged() {
    in_own_process(
        concat!(
            module_path!(),
            "::unimplemented_methods_answer_as_wine_and_are_flagged"
        ),
        || {
            let mut ctx = context();
            let at = 0x2000;
            // Clip status: null refused, else D3D_OK (and flagged).
            assert_eq!(
                IDirect3DDevice9::SetClipStatus(&mut ctx, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::GetClipStatus(&mut ctx, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert!(!faked("SetClipStatus"));
            assert_eq!(IDirect3DDevice9::SetClipStatus(&mut ctx, 0, at), S_OK);
            assert!(faked("SetClipStatus: clip status ignored"));
            ctx.memory.write::<[u32; 2]>(at, [0xdead_beef, 0xdead_beef]);
            assert_eq!(IDirect3DDevice9::GetClipStatus(&mut ctx, 0, at), S_OK);
            // Wine: dlls/wined3d/device.c wined3d_device_get_clip_status leaves it untouched.
            assert_eq!(ctx.memory.read::<[u32; 2]>(at), [0xdead_beef, 0xdead_beef]);
            assert!(faked("GetClipStatus: D3DCLIPSTATUS9 left untouched"));
            // Patches: D3D_OK, nothing drawn.
            assert_eq!(IDirect3DDevice9::DrawRectPatch(&mut ctx, 0, 1, 0, 0), S_OK);
            assert!(faked("DrawRectPatch: nothing drawn"));
            assert_eq!(IDirect3DDevice9::DrawTriPatch(&mut ctx, 0, 1, 0, 0), S_OK);
            assert!(faked("DrawTriPatch: nothing drawn"));
            // A swap chain's front buffer: D3D_OK as the device's, not E_NOTIMPL.
            assert_eq!(
                IDirect3DSwapChain9::GetFrontBufferData(&mut ctx, 0, at),
                S_OK
            );
            assert!(faked(
                "IDirect3DSwapChain9::GetFrontBufferData: destination not written"
            ));
            // ProcessVertices: refused, and said so.
            assert_eq!(
                IDirect3DDevice9::ProcessVertices(&mut ctx, 0, 0, 0, 1, 0, 0, 0),
                E_NOTIMPL
            );
            assert!(faked("ProcessVertices: E_NOTIMPL"));
        },
    );
}
