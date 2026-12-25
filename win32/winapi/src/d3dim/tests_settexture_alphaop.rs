//! IDirect3DDevice3::SetTexture updates D3DTSS_ALPHAOP immediately under legacy D3DTBLEND_MODULATE.

use super::*;
use crate::ddraw::{DirectDrawCreate, IDirectDraw, IDirectDrawSurface};
use crate::test_util::{context_with, in_own_process};

const IID: u32 = 0x2000;
const OUT: u32 = 0x2020;
const DESC: u32 = 0x2100;

fn write_iid(ctx: &mut Context, name: &str) -> u32 {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("unknown IID {name}"));
    ctx.memory.write::<[u8; 16]>(IID, g);
    IID
}

fn make_tex(ctx: &mut Context, dd: u32, with_alpha: bool) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    // DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PIXELFORMAT
    ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000);
    ctx.memory.write::<u32>(DESC + 8, 16);
    ctx.memory.write::<u32>(DESC + 12, 16);
    // DDPIXELFORMAT at offset 72
    ctx.memory.write::<u32>(DESC + 72, 32);
    ctx.memory
        .write::<u32>(DESC + 76, if with_alpha { 0x41 } else { 0x40 }); // DDPF_RGB (| DDPF_ALPHAPIXELS)
    ctx.memory.write::<u32>(DESC + 84, 32);
    ctx.memory.write::<u32>(DESC + 88, 0x00ff_0000);
    ctx.memory.write::<u32>(DESC + 92, 0x0000_ff00);
    ctx.memory.write::<u32>(DESC + 96, 0x0000_00ff);
    ctx.memory
        .write::<u32>(DESC + 100, if with_alpha { 0xff00_0000 } else { 0 });
    ctx.memory.write::<u32>(DESC + 104, 0x1000); // DDSCAPS_TEXTURE
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32, 0);
    let surf = ctx.memory.read::<u32>(OUT);
    let iid = write_iid(ctx, "IID_IDirect3DTexture2");
    assert_eq!(
        IDirectDrawSurface::QueryInterface(ctx, surf, iid, OUT) as u32,
        0
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn set_texture_updates_alphaop_immediately_for_modulate() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_texture_updates_alphaop_immediately_for_modulate"
        ),
        || {
            let mut ctx = context_with(0x80000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x60000);
            for (dll, names) in [
                ("d3dim", IDirect3D3::EXPORTS),
                ("d3dim", IDirect3DDevice3::EXPORTS),
                ("d3dim", IDirect3DTexture2::EXPORTS),
            ] {
                for (i, n) in names.iter().enumerate() {
                    crate::kernel32::register_export(dll, n, 0x400 + i as u32);
                }
            }
            unsafe {
                IDirectDraw::VTABLE = crate::test_util::RET;
                IDirectDrawSurface::VTABLE = crate::test_util::RET;
                crate::ddraw::IDirectDraw4::VTABLE = crate::test_util::RET;
                crate::ddraw::IDirectDrawSurface4::VTABLE = crate::test_util::RET;
                IDirect3DDevice::VTABLE = crate::test_util::RET;
                IDirect3DDevice2::VTABLE = crate::test_util::RET;
                IDirect3DDevice3::VTABLE = crate::test_util::RET;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0) as u32, 0);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 0, 8) as u32, 0);
            let iid = write_iid(ctx, "IID_IDirect3D3");
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32, 0);
            let d3d3 = ctx.memory.read::<u32>(OUT);

            // Create render target surface (RGB565).
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000);
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 32);
            ctx.memory.write::<u32>(DESC + 72, 32);
            ctx.memory.write::<u32>(DESC + 76, 0x40); // DDPF_RGB
            ctx.memory.write::<u32>(DESC + 84, 16);
            ctx.memory.write::<u32>(DESC + 88, 0xf800);
            ctx.memory.write::<u32>(DESC + 92, 0x07e0);
            ctx.memory.write::<u32>(DESC + 96, 0x001f);
            ctx.memory.write::<u32>(DESC + 104, 0x40 | 0x2000 | 0x4000);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32, 0);
            let rt = ctx.memory.read::<u32>(OUT);

            let hal = write_iid(ctx, "IID_IDirect3DHALDevice");
            assert_eq!(IDirect3D3::CreateDevice(ctx, d3d3, hal, rt, OUT, 0), 0);
            let dev = ctx.memory.read::<u32>(OUT);

            // Default legacy blending is D3DTBLEND_MODULATE; with no texture ALPHAOP is SELECTARG1 (2).
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, dev, 0, 4, OUT),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 2);

            // Binding a texture without an alpha channel immediately switches ALPHAOP to SELECTARG2 (3).
            let tex_no_alpha = make_tex(ctx, dd, false);
            assert_eq!(IDirect3DDevice3::SetTexture(ctx, dev, 0, tex_no_alpha), 0);
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, dev, 0, 4, OUT),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 3);

            // Binding a texture with an alpha channel switches ALPHAOP back to SELECTARG1 (2).
            let tex_alpha = make_tex(ctx, dd, true);
            assert_eq!(IDirect3DDevice3::SetTexture(ctx, dev, 0, tex_alpha), 0);
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, dev, 0, 4, OUT),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 2);

            // Unbinding restores SELECTARG1 (2).
            assert_eq!(IDirect3DDevice3::SetTexture(ctx, dev, 0, tex_no_alpha), 0);
            assert_eq!(IDirect3DDevice3::SetTexture(ctx, dev, 0, 0), 0);
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, dev, 0, 4, OUT),
                0
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 2);
        },
    );
}
