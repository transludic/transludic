//! A device's viewports as Wine's d3d_device3_AddViewport and DeleteViewport keep them
//! (dlls/ddraw/device.c; issue 1039): the device holds a reference on each it has, which
//! DeleteViewport releases; deleting one it doesn't have (or NULL) is DDERR_INVALIDPARAMS.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn delete_viewport_releases_and_refuses_strangers() {
    in_own_process(
        concat!(
            module_path!(),
            "::delete_viewport_releases_and_refuses_strangers"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            unsafe { IDirect3DViewport3::VTABLE = 0x8400 };
            let out = 0x2000;
            assert_eq!(IDirect3D3::CreateViewport(ctx, 0, out, 0), DD_OK);
            let vp = ctx.memory.read::<u32>(out);
            let refs = |vp: u32| lock().viewports.get(&vp).map_or(0, |v| v.refs);
            assert_eq!(
                IDirect3DDevice3::AddViewport(ctx, 0, 0),
                DDERR_INVALIDPARAMS
            );
            for _ in 0..3 {
                assert_eq!(IDirect3DDevice3::AddViewport(ctx, 0, vp), DD_OK);
                assert_eq!(refs(vp), 2);
                assert_eq!(IDirect3DDevice3::SetCurrentViewport(ctx, 0, vp), DD_OK);
                assert_eq!(IDirect3DDevice3::DeleteViewport(ctx, 0, vp), DD_OK);
                assert_eq!(refs(vp), 1, "AddViewport's reference released");
                assert_eq!(lock().viewport, 0, "the current viewport unset");
                assert_eq!(
                    IDirect3DDevice3::DeleteViewport(ctx, 0, vp),
                    DDERR_INVALIDPARAMS
                );
            }
            assert_eq!(
                IDirect3DDevice3::DeleteViewport(ctx, 0, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(IDirect3DViewport3::Release(ctx, vp), 0);
        },
    );
}
