//! A mesh whose claimed counts wrap its buffer sizes (issue 984). D3DXCreateMesh makes it, as
//! Microsoft's d3dx9_27 does (deusex-web tools/wineprobe/d3dx9_mesh_wrap.ms-d3dx9_27.txt:
//! 0x40000001 4-byte vertices, a 4-byte buffer, S_OK); the calls that build tables over every
//! vertex or face refuse it (E_OUTOFMEMORY) instead of tables of the claimed size. Those
//! refusals are ours, a faked! divergence (Microsoft's read past its buffers): the test checks
//! the faked refusal, not a Microsoft-recorded value.

use super::image_tests::big_context;
use super::mesh::*;
use crate::d3d9;
use crate::test_util::in_own_process;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const DECL: u32 = 0x40_0000;
const ADJ: u32 = 0x41_0000;
const E_OUTOFMEMORY: u32 = 0x8007_000e;

#[test]
fn wrapped_mesh_refuses_whole_mesh_calls() {
    in_own_process(
        concat!(module_path!(), "::wrapped_mesh_refuses_whole_mesh_calls"),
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
            // One FLOAT4 position at offset 0xfff0: 0x10000-byte vertices; 0x10001 of them wrap
            // the vertex buffer's size to 0x10000 bytes.
            for (i, e) in [elem(0xfff0, FLOAT4, USAGE_POSITION, 0), END]
                .iter()
                .enumerate()
            {
                c.memory.write::<Elem>(DECL + 8 * i as u32, *e);
            }
            let flags = D3DXMESH_32BIT | D3DXMESH_MANAGED;
            assert_eq!(D3DXCreateMesh(c, 1, 0x10001, flags, DECL, DEV, OUT), 0);
            let m = c.memory.read::<u32>(OUT);
            assert_eq!(ID3DXMesh::GetNumVertices(c, m), 0x10001);
            assert_eq!(ID3DXMesh::GenerateAdjacency(c, m, 0.0, ADJ), E_OUTOFMEMORY);
            assert_eq!(
                ID3DXMesh::ConvertPointRepsToAdjacency(c, m, 0, ADJ),
                E_OUTOFMEMORY
            );
            assert_eq!(
                ID3DXMesh::ConvertAdjacencyToPointReps(c, m, ADJ, ADJ + 64),
                E_OUTOFMEMORY
            );
            assert_eq!(D3DXComputeNormals(c, m, 0), E_OUTOFMEMORY);
            // A consistent mesh of the same declaration still works.
            assert_eq!(D3DXCreateMesh(c, 1, 3, flags, DECL, DEV, OUT), 0);
            let ok = c.memory.read::<u32>(OUT);
            assert_eq!(ID3DXMesh::GenerateAdjacency(c, ok, 0.0, ADJ), 0);
        },
    );
}
