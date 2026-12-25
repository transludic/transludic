//! C23: DX3 manual flip chain AddAttachedSurface must check only flip-chain membership
//! (flip_next), not generic attachments like a Z-buffer already attached to the back buffer.
// Wine: dlls/ddraw/surface.c ddraw_surface_attach_surface

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x20000);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw4::VTABLE = 0x8104;
        IDirectDrawSurface4::VTABLE = 0x8108;
    }
    ctx
}

fn make_v1_surface(ctx: &mut Context, dd1: u32, w: u32, h: u32, caps: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    ctx.memory
        .write::<u32>(DESC + 4, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT);
    ctx.memory.write::<u32>(DESC + 8, h);
    ctx.memory.write::<u32>(DESC + 12, w);
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn manual_flip_chain_allows_backbuffer_with_zbuffer_attached() {
    in_own_process(
        concat!(
            module_path!(),
            "::manual_flip_chain_allows_backbuffer_with_zbuffer_attached"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);

            let front = make_v1_surface(ctx, dd1, 32, 32, DDSCAPS_OFFSCREENPLAIN);
            let back = make_v1_surface(ctx, dd1, 32, 32, DDSCAPS_OFFSCREENPLAIN | DDSCAPS_3DDEVICE);
            let zbuf = make_v1_surface(ctx, dd1, 32, 32, DDSCAPS_ZBUFFER);

            // Attach Z-buffer to back buffer first, then attach back buffer to front buffer.
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, back, zbuf),
                DD_OK
            );
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, front, back),
                DD_OK
            );
            assert_eq!(flip_chain(front), vec![back]);
            assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);

            // A surface already participating in a flip chain is still rejected for a second chain.
            let other = make_v1_surface(ctx, dd1, 32, 32, DDSCAPS_OFFSCREENPLAIN);
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, other, back),
                DDERR_CANNOTATTACHSURFACE
            );

            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, front, 0, back),
                DD_OK
            );
            assert_eq!(IDirectDrawSurface4::Release(ctx, other), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, front), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, back), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, zbuf), 0);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}
