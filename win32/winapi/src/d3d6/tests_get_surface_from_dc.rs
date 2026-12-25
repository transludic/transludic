//! d3d6::GetSurfaceFromDC and IDirectDraw4::GetSurfaceFromDC.

use super::*;
use crate::test_util::{context, in_own_process};

const OUT_DD: u32 = 0x2000;
const OUT_SURF: u32 = 0x2010;
const OUT_DC: u32 = 0x2020;
const OUT_DEV_DC: u32 = 0x2030;
const DESC: u32 = 0x2100;

#[test]
fn get_surface_from_dc_returns_surface_and_validates_args() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_surface_from_dc_returns_surface_and_validates_args"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x10000);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDraw4::VTABLE = 0x8104;
                IDirectDrawSurface4::VTABLE = 0x8108;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT_DD, 0), DD_OK);
            let dd4 = lock().ddraw4;

            // Create a 32x32 32-bit offscreen surface.
            ctx.memory[DESC..][..124].fill(0);
            ctx.memory.write::<u32>(DESC, 124);
            ctx.memory.write::<u32>(
                DESC + 4,
                DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_PIXELFORMAT,
            );
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 32);
            ctx.memory
                .write::<[u32; 8]>(DESC + 72, pf_of_format(fmt::X8R8G8B8));
            ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
            assert_eq!(
                IDirectDraw4::CreateSurface(ctx, dd4, DESC, OUT_SURF, 0),
                DD_OK
            );
            let surf = ctx.memory.read::<u32>(OUT_SURF);
            assert_ne!(surf, 0);

            assert_eq!(IDirectDrawSurface4::GetDC(ctx, surf, OUT_DC), DD_OK);
            let dc = ctx.memory.read::<u32>(OUT_DC);
            assert_ne!(dc, 0);

            // Top-level GetSurfaceFromDC: NULL DC -> DDERR_NOTFOUND and clears both outputs.
            ctx.memory.write::<u32>(OUT_SURF, 0xdead_beef);
            ctx.memory.write::<u32>(OUT_DEV_DC, 0xdead_beef);
            assert_eq!(
                GetSurfaceFromDC(ctx, 0, OUT_SURF, OUT_DEV_DC),
                DDERR_NOTFOUND
            );
            assert_eq!(ctx.memory.read::<u32>(OUT_SURF), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT_DEV_DC), 0);

            // NULL surface -> E_INVALIDARG (DDERR_INVALIDPARAMS), device_dc untouched.
            ctx.memory.write::<u32>(OUT_DEV_DC, 0xdead_beef);
            assert_eq!(
                GetSurfaceFromDC(ctx, dc, 0, OUT_DEV_DC),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(ctx.memory.read::<u32>(OUT_DEV_DC), 0xdead_beef);

            // NULL device_dc -> E_INVALIDARG and clears *surface.
            ctx.memory.write::<u32>(OUT_SURF, 0xdead_beef);
            assert_eq!(GetSurfaceFromDC(ctx, dc, OUT_SURF, 0), DDERR_INVALIDPARAMS);
            assert_eq!(ctx.memory.read::<u32>(OUT_SURF), 0);

            // Valid DC -> returns surface and addrefs it.
            ctx.memory.write::<u32>(OUT_SURF, 0);
            ctx.memory.write::<u32>(OUT_DEV_DC, 0xdead_beef);
            assert_eq!(GetSurfaceFromDC(ctx, dc, OUT_SURF, OUT_DEV_DC), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT_SURF), surf);
            assert_eq!(ctx.memory.read::<u32>(OUT_DEV_DC), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, surf), 1);

            // IDirectDraw4::GetSurfaceFromDC: NULL out -> DDERR_INVALIDPARAMS.
            assert_eq!(
                IDirectDraw4::GetSurfaceFromDC(ctx, dd4, dc, 0),
                DDERR_INVALIDPARAMS
            );
            // Unknown DC -> DDERR_NOTFOUND and clears out.
            ctx.memory.write::<u32>(OUT_SURF, 0xdead_beef);
            assert_eq!(
                IDirectDraw4::GetSurfaceFromDC(ctx, dd4, 0x1234, OUT_SURF),
                DDERR_NOTFOUND
            );
            assert_eq!(ctx.memory.read::<u32>(OUT_SURF), 0);
            // Valid DC -> returns surface and addrefs it.
            assert_eq!(
                IDirectDraw4::GetSurfaceFromDC(ctx, dd4, dc, OUT_SURF),
                DD_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT_SURF), surf);
            assert_eq!(IDirectDrawSurface4::Release(ctx, surf), 1);

            assert_eq!(IDirectDrawSurface4::ReleaseDC(ctx, surf, dc), DD_OK);
            // After ReleaseDC, DC is no longer found.
            assert_eq!(
                IDirectDraw4::GetSurfaceFromDC(ctx, dd4, dc, OUT_SURF),
                DDERR_NOTFOUND
            );
        },
    );
}
