//! The device's bindings hold the object without changing the program's reference count, and
//! buffer creation refuses what Direct3D 9 refuses. Expected values from Wine's d3d9 tests:
//! dlls/d3d9/tests/device.c test_refcount (SetIndices, SetStreamSource, SetTexture leave the
//! refcount alone; GetStreamSource after SetStreamSource(NULL, 0, 0) keeps the stride),
//! test_resource_access (scratch or render-target/depth-stencil buffers are
//! D3DERR_INVALIDCALL), and visual.c release_buffer_test (releasing a bound index buffer
//! returns 0).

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
const D3DFMT_INDEX16: u32 = 101;
const D3DFVF_XYZ: u32 = 2;

fn index_buffer(ctx: &mut Context, usage: u32, pool: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    let hr = IDirect3DDevice9::CreateIndexBuffer(ctx, 0, 16, usage, D3DFMT_INDEX16, pool, OUT, 0);
    (hr, ctx.memory.read::<u32>(OUT))
}

fn vertex_buffer(ctx: &mut Context, usage: u32, pool: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    let hr = IDirect3DDevice9::CreateVertexBuffer(ctx, 0, 16, usage, D3DFVF_XYZ, pool, OUT, 0);
    (hr, ctx.memory.read::<u32>(OUT))
}

/// device.c test_refcount: SetIndices/SetStreamSource don't change the buffer's refcount
/// (CHECK_CALL "SetIndices", tmp); visual.c:5091 release_buffer_test: the program's last
/// Release of a bound index buffer returns 0, and the device keeps it alive for its draws.
#[test]
fn bindings_dont_count() {
    in_own_process(concat!(module_path!(), "::bindings_dont_count"), || {
        let mut ctx = setup();
        let (hr, ib) = index_buffer(&mut ctx, 0, D3DPOOL_DEFAULT);
        assert_eq!(hr, S_OK);
        assert_eq!(IDirect3DDevice9::SetIndices(&mut ctx, 0, ib), S_OK);
        assert_eq!(IDirect3DIndexBuffer9::AddRef(&mut ctx, ib), 2);
        assert_eq!(IDirect3DIndexBuffer9::Release(&mut ctx, ib), 1);
        assert_eq!(IDirect3DIndexBuffer9::Release(&mut ctx, ib), 0);
        assert!(lock().objects.contains_key(&ib), "bound: still alive");
        assert_eq!(lock().indices, ib);
        assert_eq!(IDirect3DDevice9::SetIndices(&mut ctx, 0, 0), S_OK);
        assert!(
            !lock().objects.contains_key(&ib),
            "unbound and released: freed"
        );

        let (hr, vb) = vertex_buffer(&mut ctx, 0, D3DPOOL_DEFAULT);
        assert_eq!(hr, S_OK);
        assert_eq!(
            IDirect3DDevice9::SetStreamSource(&mut ctx, 0, 0, vb, 0, 12),
            S_OK
        );
        assert_eq!(IDirect3DVertexBuffer9::AddRef(&mut ctx, vb), 2);
        assert_eq!(IDirect3DVertexBuffer9::Release(&mut ctx, vb), 1);
        assert_eq!(
            IDirect3DDevice9::SetStreamSource(&mut ctx, 0, 0, 0, 0, 0),
            S_OK
        );
        // device.c:1683-1686: a NULL stream keeps the offset and stride.
        let (pvb, off, stride) = (0x3100, 0x3104, 0x3108);
        ctx.memory.write::<[u32; 3]>(pvb, [!0; 3]);
        assert_eq!(
            IDirect3DDevice9::GetStreamSource(&mut ctx, 0, 0, pvb, off, stride),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 3]>(pvb), [0, 0, 12]);
        assert!(
            lock().objects.contains_key(&vb),
            "the program still holds it"
        );
        assert_eq!(IDirect3DVertexBuffer9::Release(&mut ctx, vb), 0);
        assert!(!lock().objects.contains_key(&vb));
    });
}

/// device.c test_resource_access (:14059, :14090): D3DPOOL_SCRATCH, or a usage other than
/// D3DUSAGE_DYNAMIC (render target, depth stencil), is D3DERR_INVALIDCALL; the out pointer
/// is untouched. D3DUSAGE_DYNAMIC in the default or system-memory pool is fine.
#[test]
fn buffer_create_refusals() {
    in_own_process(concat!(module_path!(), "::buffer_create_refusals"), || {
        let mut ctx = setup();
        const DYNAMIC: u32 = 0x200;
        for (usage, pool, ok) in [
            (0, D3DPOOL_DEFAULT, true),
            (DYNAMIC, D3DPOOL_DEFAULT, true),
            (0, D3DPOOL_SYSTEMMEM, true),
            (0, D3DPOOL_SCRATCH, false),
            (D3DUSAGE_RENDERTARGET, D3DPOOL_DEFAULT, false),
            (D3DUSAGE_DEPTHSTENCIL, D3DPOOL_DEFAULT, false),
        ] {
            for make in [index_buffer, vertex_buffer] {
                let (hr, out) = make(&mut ctx, usage, pool);
                if ok {
                    assert_eq!(hr, S_OK, "usage {usage:#x} pool {pool}");
                } else {
                    assert_eq!(hr, D3DERR_INVALIDCALL, "usage {usage:#x} pool {pool}");
                    assert_eq!(out, 0xdead_beef);
                }
            }
        }
    });
}
