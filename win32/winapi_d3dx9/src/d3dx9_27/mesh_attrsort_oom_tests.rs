//! ID3DXMesh::OptimizeInplace with D3DXMESHOPT_ATTRSORT whose vertex-remap buffer the guest
//! heap can't hold (the heap filled but for a smaller hole; review of issue 984): the call
//! fails with the mesh as it was, its attribute table kept (Wine: dlls/d3dx9_36/mesh.c
//! d3dx9_mesh_OptimizeInplace creates the buffer before it changes the mesh). Our own failure
//! path, no Microsoft probe.

use super::image_tests::big_context;
use super::mesh::*;
use crate::d3d9;
use crate::test_util::in_own_process;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const REMAP: u32 = 0x3100;
const TABLE: u32 = 0x3200;
const DECL: u32 = 0x40_0000;
const E_OUTOFMEMORY: u32 = 0x8007_000e;

#[test]
fn attrsort_remap_oom_keeps_table() {
    in_own_process(
        concat!(module_path!(), "::attrsort_remap_oom_keeps_table"),
        || {
            let mut ctx = big_context();
            unsafe {
                ID3DXMesh::VTABLE = crate::test_util::RET;
                d3d9::IDirect3DVertexDeclaration9::VTABLE = crate::test_util::RET;
                d3d9::IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
                d3d9::IDirect3DIndexBuffer9::VTABLE = crate::test_util::RET;
            }
            {
                let mut st = d3d9::lock();
                *st = d3d9::State::default();
                d3d9::reset_states(&mut st, true, 640, 480);
            }
            let c = &mut ctx;
            for (i, e) in [elem(0, FLOAT1, USAGE_POSITION, 0), END].iter().enumerate() {
                c.memory.write::<Elem>(DECL + 8 * i as u32, *e);
            }
            let flags = D3DXMESH_32BIT | D3DXMESH_MANAGED;
            assert_eq!(D3DXCreateMesh(c, 1, 0x4000, flags, DECL, DEV, OUT), 0);
            let m = c.memory.read::<u32>(OUT);
            let opt = D3DXMESHOPT_ATTRSORT | D3DXMESHOPT_IGNOREVERTS;
            // Without a vertex remap: sorted, one attribute range.
            assert_eq!(ID3DXMesh::OptimizeInplace(c, m, opt, 0, 0, 0, 0), 0);
            assert_eq!(ID3DXMesh::GetAttributeTable(c, m, 0, TABLE), 0);
            assert_eq!(c.memory.read::<u32>(TABLE), 1);
            // The guest heap filled but for 32 KB: room for the call's small scratch blocks,
            // not for the 64 KB vertex remap (0x4000 vertices), so that buffer is what fails.
            let hole = crate::kernel32::lock()
                .process_heap
                .try_alloc(&mut c.memory, 0x8000)
                .unwrap();
            for size in [0x1_0000, 0x1000, 0x100, 0x10, 4] {
                while crate::kernel32::lock()
                    .process_heap
                    .try_alloc(&mut c.memory, size)
                    .is_some()
                {}
            }
            crate::kernel32::lock()
                .process_heap
                .free(&mut c.memory, hole);
            assert_eq!(
                ID3DXMesh::OptimizeInplace(c, m, opt, 0, 0, 0, REMAP),
                E_OUTOFMEMORY
            );
            assert_eq!(ID3DXMesh::GetAttributeTable(c, m, 0, TABLE), 0);
            assert_eq!(c.memory.read::<u32>(TABLE), 1);
        },
    );
}
