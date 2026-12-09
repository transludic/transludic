//! D3D9 behaviour the ddraw-coverage lane checked against Wine 12 (its own module, so other
//! branches' tests appended to edge_tests.rs don't collide): AutoGenFilterType and
//! GetFunction/GetDeclaration's size handling.

use super::*;
use crate::test_util::{context, in_own_process};

/// Get/SetAutoGenFilterType as wtrace recorded them under Wine 12 (issue 573) and Wine's
/// dlls/d3d9/texture.c has them: a 2D or cube texture starts at D3DTEXF_LINEAR with
/// D3DUSAGE_AUTOGENMIPMAP, D3DTEXF_NONE without; D3DTEXF_NONE can't be set; a volume texture
/// answers D3DTEXF_NONE and refuses every Set. RegisterSoftwareDevice is D3D_OK (issue 572,
/// wined3d_register_software_device's stub).
#[test]
fn autogen_filter_type_as_wine() {
    in_own_process(
        concat!(module_path!(), "::autogen_filter_type_as_wine"),
        || {
            let mut ctx = context();
            let (auto, plain) = (0xf000, 0xf004);
            {
                let mut st = lock();
                st.objects.insert(
                    auto,
                    Object {
                        refs: 1,
                        usage: 0x400,
                        ..Default::default()
                    },
                );
                st.objects.insert(
                    plain,
                    Object {
                        refs: 1,
                        ..Default::default()
                    },
                );
            }
            assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, auto), 2);
            assert_eq!(
                IDirect3DCubeTexture9::GetAutoGenFilterType(&mut ctx, plain),
                0
            );
            assert_eq!(
                IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, auto, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DTexture9::SetAutoGenFilterType(&mut ctx, plain, 1),
                S_OK
            );
            assert_eq!(IDirect3DTexture9::GetAutoGenFilterType(&mut ctx, plain), 1);
            assert_eq!(
                IDirect3DVolumeTexture9::GetAutoGenFilterType(&mut ctx, auto),
                0
            );
            assert_eq!(
                IDirect3DVolumeTexture9::SetAutoGenFilterType(&mut ctx, auto, 2),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3D9::RegisterSoftwareDevice(&mut ctx, 0, 0), S_OK);
        },
    );
}

/// GetFunction and GetDeclaration size handling as tools/wineprobe/d3d9_bytecode.c recorded
/// them under Wine 12 (issue 599; wined3d_shader_get_byte_code,
/// d3d9_vertex_declaration_GetDeclaration): a NULL buffer answers the size; a smaller *size is
/// D3DERR_INVALIDCALL with nothing written; an exact or larger one gets the bytecode and keeps
/// its *size; GetDeclaration always writes the count.
// provenance: wine-informed dlls/wined3d/shader.c wined3d_shader_get_byte_code
#[test]
fn bytecode_size_as_wine() {
    in_own_process(concat!(module_path!(), "::bytecode_size_as_wine"), || {
        let mut ctx = context();
        let (vs, decl, size, buf) = (0xf000, 0xf004, 0x2000, 0x2100);
        let code: Vec<u8> = [
            0xfffe0101u32,
            0x0000001f,
            0x80000000,
            0x900f0000,
            0x00000001,
            0xc00f0000,
            0x90e40000,
            0x0000ffff,
        ]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
        let elems: Vec<u8> = [0u32, 0x0002_0000, 0, 0x00ff_0000, 0x0011_0000]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(16)
            .collect();
        {
            let mut st = lock();
            st.objects.insert(
                vs,
                Object {
                    refs: 1,
                    blob: code.clone(),
                    ..Default::default()
                },
            );
            st.objects.insert(
                decl,
                Object {
                    refs: 1,
                    blob: elems.clone(),
                    ..Default::default()
                },
            );
        }
        let len = code.len() as u32;
        ctx.memory.write::<u32>(size, 0xdead);
        assert_eq!(
            IDirect3DVertexShader9::GetFunction(&mut ctx, vs, 0, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(size), len);
        ctx.memory.write::<u32>(size, len - 4);
        ctx.memory.write::<u32>(buf, 0xcccc_cccc);
        assert_eq!(
            IDirect3DVertexShader9::GetFunction(&mut ctx, vs, buf, size),
            D3DERR_INVALIDCALL
        );
        assert_eq!(ctx.memory.read::<u32>(size), len - 4);
        assert_eq!(ctx.memory.read::<u32>(buf), 0xcccc_cccc);
        ctx.memory.write::<u32>(size, len + 16);
        assert_eq!(
            IDirect3DVertexShader9::GetFunction(&mut ctx, vs, buf, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(size), len + 16);
        assert_eq!(ctx.memory.read::<u32>(buf), 0xfffe0101);
        // A buffer past the end of guest memory: refused, not a host panic.
        ctx.memory.write::<u32>(size, len);
        let end = 0xffff_fff0;
        assert_eq!(
            IDirect3DVertexShader9::GetFunction(&mut ctx, vs, end, size),
            D3DERR_INVALIDCALL
        );
        ctx.memory.write::<u32>(size, 0xdead);
        assert_eq!(
            IDirect3DVertexDeclaration9::GetDeclaration(&mut ctx, decl, 0, size),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(size), 2);
    });
}
