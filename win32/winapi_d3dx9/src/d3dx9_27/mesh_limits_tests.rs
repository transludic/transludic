//! D3DXCreateMesh's size limits as Microsoft's d3dx9_27 has them (issue 1213): a 16-bit mesh
//! takes at most 0xfffe faces and 0xfffe vertices, a 32-bit one fewer than 0xffffffff
//! vertices. Expected values: the native Microsoft DLL's answers recorded in
//! tools/wineprobe/d3dx9_mesh_limits.ms-d3dx9_27.txt (probe d3dx9_mesh_limits.c; Wine accepts
//! 0x10000 vertices in a 16-bit mesh and answers E_OUTOFMEMORY for 0x2aaaaaab faces).

use super::image_tests::big_context;
use super::mesh::*;
use super::*;
use crate::d3d9;
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const DECL: u32 = 0x3100;

fn setup() -> Context {
    let mut ctx = big_context();
    unsafe {
        ID3DXMesh::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexDeclaration9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DVertexBuffer9::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DIndexBuffer9::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    // One FLOAT1 position, D3DDECL_END.
    let mut decl = Vec::new();
    decl.extend_from_slice(&[0u8, 0, 0, 0, 0, 0, 0, 0]);
    decl.extend_from_slice(&[0xff, 0, 0, 0, 17, 0, 0, 0]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, DECL, &decl));
    ctx
}

const INVALIDCALL: u32 = 0x8876_086c;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const SYSTEMMEM: u32 = 0x110; // D3DXMESH_SYSTEMMEM
const BIT32: u32 = D3DXMESH_32BIT;

#[test]
fn create_mesh_limits() {
    in_own_process(concat!(module_path!(), "::create_mesh_limits"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        // (faces, vertices, options, Microsoft's result), from the .ms-d3dx9_27.txt file.
        for (faces, verts, options, want) in [
            (1, 3, SYSTEMMEM, S_OK),
            (0xfffe, 3, SYSTEMMEM, S_OK),
            (0xffff, 3, SYSTEMMEM, INVALIDCALL),
            (0x10000, 3, SYSTEMMEM, INVALIDCALL),
            (0x2aaa_aaab, 3, SYSTEMMEM, INVALIDCALL),
            (1, 0xfffe, SYSTEMMEM, S_OK),
            (1, 0xffff, SYSTEMMEM, INVALIDCALL),
            (1, 0x10000, SYSTEMMEM, INVALIDCALL),
            (1, 0x10000, BIT32 | SYSTEMMEM, S_OK),
            (0x10000, 0x10000, BIT32 | SYSTEMMEM, S_OK),
            (1, 0xffff_ffff, BIT32 | SYSTEMMEM, INVALIDCALL),
            (1, 0xffff, D3DXMESH_MANAGED, INVALIDCALL),
            (1, 0xfffe, D3DXMESH_MANAGED, S_OK),
            // 0x3fffffff 32-bit faces want an index buffer of 4 GB less 12 bytes, which the
            // device refuses (E_OUTOFMEMORY, as Microsoft).
            (0x3fff_ffff, 3, BIT32 | SYSTEMMEM, E_OUTOFMEMORY),
            // 0x40000000 faces wrap the index buffer's size to 0: E_INVALIDARG.
            (0x4000_0000, 3, BIT32 | SYSTEMMEM, E_INVALIDARG),
            // 0x80000000 faces wrap it to 0 as well (recorded in d3dx9_mesh_limits2); so do
            // 0xc0000000 (d3dx9_mesh_wrap2.ms-d3dx9_27.txt).
            (0x8000_0000, 3, BIT32 | SYSTEMMEM, E_INVALIDARG),
            (0xc000_0000, 3, BIT32 | SYSTEMMEM, E_INVALIDARG),
            // Microsoft answers S_OK for these two, because the size wraps to 12 and 8 bytes
            // (a mesh that claims faces its buffer lacks); ours refuses them.
            (0x4000_0001, 3, BIT32 | SYSTEMMEM, E_OUTOFMEMORY),
            (0x5555_5556, 3, BIT32 | SYSTEMMEM, E_OUTOFMEMORY),
        ] {
            c.memory.write::<u32>(OUT, 0);
            let hr = D3DXCreateMesh(c, faces, verts, options, DECL, DEV, OUT);
            assert_eq!(
                hr, want,
                "faces {faces:#x}, vertices {verts:#x}, options {options:#x}"
            );
            if hr == S_OK {
                let m = c.memory.read::<u32>(OUT);
                assert_eq!(ID3DXMesh::GetNumFaces(c, m), faces);
                assert_eq!(ID3DXMesh::GetNumVertices(c, m), verts);
                ID3DXMesh::Release(c, m);
            }
        }
    });
}

/// Sizes that wrap in 32 bits, as Microsoft's d3dx9_27 answered them in
/// d3dx9_mesh_wrap2.ms-d3dx9_27.txt (and d3dx9_mesh_limits2 for 0x80000000 faces): a vertex or
/// index buffer whose byte size wraps to 0 is E_INVALIDARG with the out pointer NULL. Other
/// wrapped sizes are taken. The cases ours doesn't take are listed with what ours answers.
#[test]
fn create_mesh_wrapped_buffer_sizes() {
    in_own_process(
        concat!(module_path!(), "::create_mesh_wrapped_buffer_sizes"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            // (faces, vertices, vertex type: FLOAT1 4 bytes, FLOAT2 8, FLOAT3 12, FLOAT4 16;
            // Microsoft's result; ours where it differs).
            for (faces, verts, ty, want, ours) in [
                (1, 0x4000_0000, 0, E_INVALIDARG, E_INVALIDARG),
                (1, 0x4000_0001, 0, S_OK, S_OK),
                (1, 0x2000_0000, 1, E_INVALIDARG, E_INVALIDARG),
                (1, 0x1000_0000, 3, E_INVALIDARG, E_INVALIDARG),
                (1, 0x5555_5556, 2, S_OK, S_OK),
                (1, 0x8000_0000, 0, E_INVALIDARG, E_INVALIDARG),
                (0x2000_0000, 3, 2, E_OUTOFMEMORY, E_OUTOFMEMORY),
                (0x8000_0000, 3, 2, E_INVALIDARG, E_INVALIDARG),
                (0xc000_0000, 3, 2, E_INVALIDARG, E_INVALIDARG),
                (1, 0x3fff_ffff, 0, S_OK, S_OK),
                (0x1555_5555, 3, 2, S_OK, E_OUTOFMEMORY),
                (0x1555_5556, 3, 2, S_OK, E_OUTOFMEMORY),
            ] {
                let mut decl = vec![0u8; 16];
                decl[4] = ty;
                decl[8..16].copy_from_slice(&[0xff, 0, 0, 0, 17, 0, 0, 0]);
                assert!(crate::guest::write_bytes(&mut c.memory, DECL, &decl));
                c.memory.write::<u32>(OUT, 0x1234);
                let hr = D3DXCreateMesh(c, faces, verts, BIT32 | SYSTEMMEM, DECL, DEV, OUT);
                assert_eq!(
                    hr, ours,
                    "faces {faces:#x}, vertices {verts:#x}, type {ty}; Microsoft {want:#x}"
                );
                if hr != S_OK {
                    assert_eq!(c.memory.read::<u32>(OUT), 0, "{faces:#x} {verts:#x}");
                } else {
                    let m = c.memory.read::<u32>(OUT);
                    ID3DXMesh::Release(c, m);
                }
            }
        },
    );
}

/// How often a faked! site of area d3dx9 whose text starts with `what` has been hit.
fn hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|s| s.1 == "d3dx9" && s.2.starts_with(what))
        .map(|s| s.3)
        .sum()
}

/// Only meshes where ours answers E_OUTOFMEMORY and Microsoft S_OK are recorded as differing:
/// 0x20000000 and 0x3fffffff faces are E_OUTOFMEMORY in both (d3dx9_mesh_wrap2.ms-d3dx9_27.txt).
#[test]
fn create_mesh_differs_only_where_microsoft_answers_s_ok() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_mesh_differs_only_where_microsoft_answers_s_ok"
        ),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let what = "D3DXCreateMesh:";
            let before = hits(what);
            for faces in [0x2000_0000, 0x3fff_ffff] {
                let hr = D3DXCreateMesh(c, faces, 3, BIT32 | SYSTEMMEM, DECL, DEV, OUT);
                assert_eq!(hr, E_OUTOFMEMORY, "{faces:#x}");
            }
            assert_eq!(hits(what), before);
            let hr = D3DXCreateMesh(c, 0x1555_5555, 3, BIT32 | SYSTEMMEM, DECL, DEV, OUT);
            assert_eq!(hr, E_OUTOFMEMORY);
            assert_eq!(hits(what), before + 1);
        },
    );
}

/// D3DXCreateMesh writes NULL to the out pointer when it fails with E_OUTOFMEMORY or
/// E_INVALIDARG (recorded); the clone calls leave the caller's pointer alone (not recorded).
#[test]
fn out_pointer_after_a_failed_create_or_clone() {
    let mut ctx = setup();
    let c = &mut ctx;
    for hr in [E_OUTOFMEMORY, E_INVALIDARG] {
        c.memory.write::<u32>(OUT, 0x1234);
        assert_eq!(out_mesh(c, Err(hr), OUT, true), hr);
        assert_eq!(c.memory.read::<u32>(OUT), 0, "create {hr:#x}");
        c.memory.write::<u32>(OUT, 0x1234);
        assert_eq!(out_mesh(c, Err(hr), OUT, false), hr);
        assert_eq!(c.memory.read::<u32>(OUT), 0x1234, "clone {hr:#x}");
    }
}
