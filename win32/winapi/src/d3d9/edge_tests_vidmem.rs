//! GetAvailableTextureMem drops by what D3DPOOL_DEFAULT resources take and comes back when
//! they go. Expected values from Wine's dlls/d3d9/tests/device.c test_vidmem_accounting: 20
//! 1024x1024 X8R8G8B8 render-target textures take more than 40 MB; managed and system-memory
//! resources aren't counted (wined3d's resource_init counts only resources without CPU access).

use super::*;
use crate::test_util::{context_with, in_own_process};

const OUT: u32 = 0x3000;

/// A heap for the new objects, and stand-in vtables (com::new_object looks them up in the
/// program's layout, which a unit test has none of; nothing calls through them here).
fn setup() -> Context {
    let mut ctx = context_with(0x10_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    unsafe {
        IDirect3DIndexBuffer9::VTABLE = crate::test_util::RET;
        IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
        IDirect3DTexture9::VTABLE = crate::test_util::RET;
        IDirect3DSurface9::VTABLE = crate::test_util::RET;
    }
    ctx
}
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DPOOL_MANAGED: u32 = 1;

#[test]
fn default_pool_counts() {
    in_own_process(concat!(module_path!(), "::default_pool_counts"), || {
        let mut ctx = setup();
        let start = IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0);
        let mut textures = Vec::new();
        for _ in 0..20 {
            let hr = IDirect3DDevice9::CreateTexture(
                &mut ctx,
                0,
                1024,
                1024,
                1,
                D3DUSAGE_RENDERTARGET,
                D3DFMT_X8R8G8B8,
                D3DPOOL_DEFAULT,
                OUT,
                0,
            );
            assert_eq!(hr, S_OK);
            textures.push(ctx.memory.read::<u32>(OUT));
        }
        let end = IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0);
        assert!(start > end, "available memory decreases ({start} -> {end})");
        assert!(
            start - end > 1024 * 1024 * 2 * 20,
            "at least 40 MB ({})",
            start - end
        );

        // Managed and system-memory resources keep a CPU copy: not counted.
        for pool in [D3DPOOL_MANAGED, D3DPOOL_SYSTEMMEM] {
            let hr = IDirect3DDevice9::CreateTexture(
                &mut ctx,
                0,
                1024,
                1024,
                1,
                0,
                D3DFMT_X8R8G8B8,
                pool,
                OUT,
                0,
            );
            assert_eq!(hr, S_OK);
            assert_eq!(IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0), end);
            let t = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, t), 0);
        }

        for t in textures {
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, t), 0);
        }
        assert_eq!(IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0), start);
    });
}
