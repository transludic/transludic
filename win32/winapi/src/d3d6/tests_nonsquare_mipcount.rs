//! C22: for non-square mipmapped textures, an explicit DDSD_MIPMAPCOUNT is clamped by the larger
//! side (w.max(h)); the smaller side (w.min(h)) applies only when DDSD_MIPMAPCOUNT is omitted.
// Wine: dlls/ddraw/surface.c ddraw_surface_create

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2200;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x30000);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw4::VTABLE = 0x8104;
        IDirectDrawSurface4::VTABLE = 0x8108;
    }
    ctx
}

fn create_mip_tex(ctx: &mut Context, dd1: u32, w: u32, h: u32, explicit_mips: Option<u32>) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    let mut flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
    if let Some(m) = explicit_mips {
        flags |= DDSD_MIPMAPCOUNT;
        ctx.memory.write::<u32>(DESC + 24, m);
    }
    ctx.memory.write::<u32>(DESC + 4, flags);
    ctx.memory.write::<u32>(DESC + 8, h);
    ctx.memory.write::<u32>(DESC + 12, w);
    ctx.memory.write::<u32>(
        DESC + 104,
        DDSCAPS_TEXTURE | DDSCAPS_MIPMAP | DDSCAPS_COMPLEX,
    );
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
    ctx.memory.read::<u32>(OUT)
}

fn mip_count_of(ctx: &mut Context, s: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    assert_eq!(IDirectDrawSurface4::GetSurfaceDesc(ctx, s, DESC), DD_OK);
    ctx.memory.read::<u32>(DESC + 24)
}

#[test]
fn nonsquare_explicit_mipcount_clamped_by_larger_side() {
    in_own_process(
        concat!(
            module_path!(),
            "::nonsquare_explicit_mipcount_clamped_by_larger_side"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);

            // 256x64 with explicit dwMipMapCount = 9 -> all 9 levels (down to 1x1).
            let s1 = create_mip_tex(ctx, dd1, 256, 64, Some(9));
            assert_eq!(mip_count_of(ctx, s1), 9);

            // 64x256 with explicit dwMipMapCount = 8 -> 8 levels.
            let s2 = create_mip_tex(ctx, dd1, 64, 256, Some(8));
            assert_eq!(mip_count_of(ctx, s2), 8);

            // 256x64 with explicit dwMipMapCount = 20 -> clamped to larger side (9).
            let s3 = create_mip_tex(ctx, dd1, 256, 64, Some(20));
            assert_eq!(mip_count_of(ctx, s3), 9);

            // 128x32 without DDSD_MIPMAPCOUNT -> default stops at smaller side (6).
            let s4 = create_mip_tex(ctx, dd1, 128, 32, None);
            assert_eq!(mip_count_of(ctx, s4), 6);

            for s in [s1, s2, s3, s4] {
                assert_eq!(IDirectDrawSurface4::Release(ctx, s), 0);
            }
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}
