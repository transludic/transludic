//! QueryInterface and AddRef of every Direct3D 9 interface (Wine's d3d9 tests: device.c
//! test_refcount and the per-object QueryInterface checks, d3d9ex.c test_qi_base_to_ex): the
//! object's own interface, those it derives from and IUnknown answer with the object and a
//! reference; any other IID is E_NOINTERFACE with a null pointer.

use super::*;
use crate::test_util::{context, in_own_process};

const IID: u32 = 0x2000;
const OUT: u32 = 0x3000;

type Qi = fn(&mut Context, u32, u32, u32) -> u32;
type AddRef = fn(&mut Context, u32) -> u32;

fn iid(ctx: &mut Context, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .unwrap_or_else(|| panic!("{name}"))
        .1;
    ctx.memory.write::<[u8; 16]>(IID, g);
}

#[test]
fn query_interface_and_addref() {
    in_own_process(
        concat!(module_path!(), "::query_interface_and_addref"),
        || {
            let mut ctx = context();
            let resource = "IID_IDirect3DResource9";
            let base = "IID_IDirect3DBaseTexture9";
            let cases: &[(Kind, &str, &[&str], Qi, AddRef)] = &[
                (
                    Kind::D3D,
                    "IID_IDirect3D9",
                    &[],
                    IDirect3D9::QueryInterface,
                    IDirect3D9::AddRef,
                ),
                (
                    Kind::Device,
                    "IID_IDirect3DDevice9",
                    &[],
                    IDirect3DDevice9::QueryInterface,
                    IDirect3DDevice9::AddRef,
                ),
                (
                    Kind::SwapChain,
                    "IID_IDirect3DSwapChain9",
                    &[],
                    IDirect3DSwapChain9::QueryInterface,
                    IDirect3DSwapChain9::AddRef,
                ),
                (
                    Kind::Surface,
                    "IID_IDirect3DSurface9",
                    &[resource],
                    IDirect3DSurface9::QueryInterface,
                    IDirect3DSurface9::AddRef,
                ),
                (
                    Kind::Volume,
                    "IID_IDirect3DVolume9",
                    &[],
                    IDirect3DVolume9::QueryInterface,
                    IDirect3DVolume9::AddRef,
                ),
                (
                    Kind::VertexBuffer,
                    "IID_IDirect3DVertexBuffer9",
                    &[resource],
                    IDirect3DVertexBuffer9::QueryInterface,
                    IDirect3DVertexBuffer9::AddRef,
                ),
                (
                    Kind::IndexBuffer,
                    "IID_IDirect3DIndexBuffer9",
                    &[resource],
                    IDirect3DIndexBuffer9::QueryInterface,
                    IDirect3DIndexBuffer9::AddRef,
                ),
                (
                    Kind::Texture,
                    "IID_IDirect3DTexture9",
                    &[base, resource],
                    IDirect3DTexture9::QueryInterface,
                    IDirect3DTexture9::AddRef,
                ),
                (
                    Kind::CubeTexture,
                    "IID_IDirect3DCubeTexture9",
                    &[base, resource],
                    IDirect3DCubeTexture9::QueryInterface,
                    IDirect3DCubeTexture9::AddRef,
                ),
                (
                    Kind::VolumeTexture,
                    "IID_IDirect3DVolumeTexture9",
                    &[base, resource],
                    IDirect3DVolumeTexture9::QueryInterface,
                    IDirect3DVolumeTexture9::AddRef,
                ),
                (
                    Kind::VertexDeclaration,
                    "IID_IDirect3DVertexDeclaration9",
                    &[],
                    IDirect3DVertexDeclaration9::QueryInterface,
                    IDirect3DVertexDeclaration9::AddRef,
                ),
                (
                    Kind::VertexShader,
                    "IID_IDirect3DVertexShader9",
                    &[],
                    IDirect3DVertexShader9::QueryInterface,
                    IDirect3DVertexShader9::AddRef,
                ),
                (
                    Kind::PixelShader,
                    "IID_IDirect3DPixelShader9",
                    &[],
                    IDirect3DPixelShader9::QueryInterface,
                    IDirect3DPixelShader9::AddRef,
                ),
                (
                    Kind::StateBlock,
                    "IID_IDirect3DStateBlock9",
                    &[],
                    IDirect3DStateBlock9::QueryInterface,
                    IDirect3DStateBlock9::AddRef,
                ),
                (
                    Kind::Query,
                    "IID_IDirect3DQuery9",
                    &[],
                    IDirect3DQuery9::QueryInterface,
                    IDirect3DQuery9::AddRef,
                ),
            ];
            // Interfaces no plain Direct3D 9 object has (the Ex ones: d3d9ex.c test_qi_base_to_ex).
            let foreign = [
                "IID_IDirect3D9Ex",
                "IID_IDirect3DDevice9Ex",
                "IID_IDirect3DSwapChain9Ex",
            ];
            for (n, (kind, own, more, qi, addref)) in cases.iter().enumerate() {
                let this = 0xa000_0000 + n as u32 * 0x10;
                lock().objects.insert(
                    this,
                    Object {
                        refs: 1,
                        kind: Some(*kind),
                        ..Default::default()
                    },
                );
                let refs = |this| lock().objects[&this].refs;
                assert_eq!(addref(&mut ctx, this), 2, "{own} AddRef");
                for ok in std::iter::once(own)
                    .chain(more.iter())
                    .chain(["IID_IUnknown"].iter())
                {
                    iid(&mut ctx, ok);
                    ctx.memory.write::<u32>(OUT, 0xdead);
                    let before = refs(this);
                    assert_eq!(qi(&mut ctx, this, IID, OUT), S_OK, "{own}: {ok}");
                    assert_eq!(ctx.memory.read::<u32>(OUT), this, "{own}: {ok}");
                    assert_eq!(refs(this), before + 1, "{own}: {ok} takes a reference");
                }
                let others = cases
                    .iter()
                    .map(|c| c.1)
                    .chain(foreign)
                    .chain([resource, base])
                    .filter(|o| o != own && !more.contains(o));
                for no in others {
                    iid(&mut ctx, no);
                    ctx.memory.write::<u32>(OUT, 0xdead);
                    let before = refs(this);
                    assert_eq!(qi(&mut ctx, this, IID, OUT), E_NOINTERFACE, "{own}: {no}");
                    assert_eq!(ctx.memory.read::<u32>(OUT), 0, "{own}: {no}");
                    assert_eq!(refs(this), before, "{own}: {no}");
                }
            }
        },
    );
}

/// The sampler dcls a ps_3_0 declares (dcl_volume s0, dcl_2d s2), for the mismatched-sampler
/// draw key; shader model 1 has none.
#[test]
fn sampler_dcls_of_a_pixel_shader() {
    let words = [
        0xffff0300u32,
        0x0200001f,
        0xa0000000,
        0xa00f0800,
        0x0200001f,
        0x90000000,
        0xa00f0802,
        0x0000ffff,
    ];
    let blob: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert_eq!(sampler_dcls(&blob), (1, 4));
    assert_eq!(sampler_dcls(&0xffff0101u32.to_le_bytes()), (0, 0));
}

/// Wine's device.c test_refcount CHECK_SURFACE_CONTAINER: the back buffer's container is its
/// swap chain (IID_IDirect3DSwapChain9 answers with the chain), a depth stencil's the device.
#[test]
fn back_buffer_container_is_swap_chain() {
    in_own_process(
        concat!(module_path!(), "::back_buffer_container_is_swap_chain"),
        || {
            let mut ctx = context();
            let (device, chain, back, depth) = (0xa100_0000, 0xa100_0010, 0xa100_0020, 0xa100_0030);
            {
                let mut st = lock();
                for (id, kind) in [
                    (device, Kind::Device),
                    (chain, Kind::SwapChain),
                    (back, Kind::Surface),
                    (depth, Kind::Surface),
                ] {
                    st.objects.insert(
                        id,
                        Object {
                            refs: 1,
                            kind: Some(kind),
                            ..Default::default()
                        },
                    );
                }
                st.device = device;
                st.swapchain = chain;
                st.backbuffer = back;
            }
            iid(&mut ctx, "IID_IDirect3DSwapChain9");
            ctx.memory.write::<u32>(OUT, 0x1337_c0d3);
            assert_eq!(
                IDirect3DSurface9::GetContainer(&mut ctx, back, IID, OUT),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), chain);
            iid(&mut ctx, "IID_IDirect3DDevice9");
            ctx.memory.write::<u32>(OUT, 0x1337_c0d3);
            assert_eq!(
                IDirect3DSurface9::GetContainer(&mut ctx, depth, IID, OUT),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), device);
        },
    );
}
