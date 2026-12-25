//! Mipmap creation without DDSCAPS_COMPLEX, sublevel mipmap counts, non-chain detach error,
//! and surface clipper attachment/validation in d3d6.

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2200;
const CAPS: u32 = 0x2220;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x30000);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw4::VTABLE = 0x8104;
        IDirectDrawSurface4::VTABLE = 0x8108;
        IDirectDrawClipper::VTABLE = 0x810c;
    }
    ctx
}

#[test]
fn mipmap_complex_counts_detach_and_clippers() {
    in_own_process(
        concat!(
            module_path!(),
            "::mipmap_complex_counts_detach_and_clippers"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);

            // 1. DDSCAPS_TEXTURE | DDSCAPS_MIPMAP without DDSCAPS_COMPLEX -> 1 level only.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory
                .write::<u32>(DESC + 4, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT);
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 128);
            ctx.memory
                .write::<u32>(DESC + 104, DDSCAPS_TEXTURE | DDSCAPS_MIPMAP);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
            let single = ctx.memory.read::<u32>(OUT);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(
                IDirectDrawSurface4::GetSurfaceDesc(ctx, single, DESC),
                DD_OK
            );
            assert_eq!(ctx.memory.read::<u32>(DESC + 24), 1);

            // 2. With DDSCAPS_COMPLEX on 128x32 -> 6 levels (min(128,32) = 32 -> 6), and
            // sublevel reports 5 remaining levels.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory
                .write::<u32>(DESC + 4, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT);
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 128);
            ctx.memory.write::<u32>(
                DESC + 104,
                DDSCAPS_TEXTURE | DDSCAPS_MIPMAP | DDSCAPS_COMPLEX,
            );
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
            let mip0 = ctx.memory.read::<u32>(OUT);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface4::GetSurfaceDesc(ctx, mip0, DESC), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(DESC + 24), 6);

            ctx.memory.write::<u32>(CAPS, DDSCAPS_MIPMAP);
            assert_eq!(
                IDirectDrawSurface4::GetAttachedSurface(ctx, mip0, CAPS, OUT),
                DD_OK
            );
            let mip1 = ctx.memory.read::<u32>(OUT);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface4::GetSurfaceDesc(ctx, mip1, DESC), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(DESC + 24), 5);
            IDirectDrawSurface4::Release(ctx, mip1);

            // 2b. R30: explicit DDSD_MIPMAPCOUNT with dwMipMapCount == 0 -> DDERR_INVALIDPARAMS.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(
                DESC + 4,
                DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_MIPMAPCOUNT,
            );
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 32);
            ctx.memory.write::<u32>(DESC + 24, 0);
            ctx.memory.write::<u32>(
                DESC + 104,
                DDSCAPS_TEXTURE | DDSCAPS_MIPMAP | DDSCAPS_COMPLEX,
            );
            assert_eq!(
                IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0),
                DDERR_INVALIDPARAMS
            );

            // 3. DeleteAttachedSurface on a surface with no flip chain returns
            // DDERR_CANNOTDETACHSURFACE.
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, single, 0, mip0),
                DDERR_CANNOTDETACHSURFACE
            );

            // 4. SetClipper / GetClipper refcounting and invalid clipper handling.
            assert_eq!(
                IDirectDrawSurface4::GetClipper(ctx, single, OUT),
                0x8876_0238 // DDERR_NOCLIPPERATTACHED
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                IDirectDrawSurface4::GetClipper(ctx, single, 0),
                DDERR_INVALIDPARAMS
            );

            assert_eq!(IDirectDraw::CreateClipper(ctx, dd1, 0, OUT, 0), DD_OK);
            let clipper = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface4::SetClipper(ctx, single, clipper), DD_OK);
            assert_eq!(IDirectDrawSurface4::GetClipper(ctx, single, OUT), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), clipper);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 2);
            assert_eq!(IDirectDrawSurface4::SetClipper(ctx, single, 0), DD_OK);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 0);

            // Invalid/already-released clipper returns 0 on AddRef/Release and
            // DDERR_INVALIDPARAMS on IsClipListChanged/Initialize without clobbering out.
            assert_eq!(IDirectDrawClipper::AddRef(ctx, clipper), 0);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 0);
            ctx.memory.write::<u32>(OUT, 0x1234);
            assert_eq!(
                IDirectDrawClipper::IsClipListChanged(ctx, clipper, OUT),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0x1234);
            assert_eq!(
                IDirectDrawClipper::Initialize(ctx, clipper, dd1, 0),
                DDERR_INVALIDPARAMS
            );
        },
    );
}
