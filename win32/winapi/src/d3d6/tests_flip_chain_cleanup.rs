//! C31: releasing the front of a flipping chain with implicit back buffers must detach and
//! release manually-attached buffers following those implicit buffers rather than leaking them.
// Wine: dlls/ddraw/surface.c ddraw_surface_cleanup

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;
const CAPS: u32 = 0x2120;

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

#[test]
fn releasing_chain_front_detaches_manual_buffer_past_implicit_backbuffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::releasing_chain_front_detaches_manual_buffer_past_implicit_backbuffer"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);

            // Create a DX3 flippable offscreen surface with 1 implicit back buffer.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(
                DESC + 4,
                DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_BACKBUFFERCOUNT,
            );
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 32);
            ctx.memory.write::<u32>(DESC + 20, 1);
            ctx.memory.write::<u32>(
                DESC + 104,
                DDSCAPS_OFFSCREENPLAIN | DDSCAPS_FLIP | DDSCAPS_COMPLEX,
            );
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
            let front = ctx.memory.read::<u32>(OUT);

            // Fetch the implicit back buffer.
            ctx.memory.write::<u32>(CAPS, DDSCAPS_BACKBUFFER);
            assert_eq!(
                IDirectDrawSurface4::GetAttachedSurface(ctx, front, CAPS, OUT),
                DD_OK
            );
            let implicit_back = ctx.memory.read::<u32>(OUT);
            assert_eq!(surf(implicit_back).map(|s| s.root), Some(front));

            // Create a standalone surface and manually attach it after the implicit back buffer.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory
                .write::<u32>(DESC + 4, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT);
            ctx.memory.write::<u32>(DESC + 8, 32);
            ctx.memory.write::<u32>(DESC + 12, 32);
            ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
            let manual = ctx.memory.read::<u32>(OUT);

            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, implicit_back, manual),
                DD_OK
            );
            assert_eq!(surf(manual).map(|s| s.refs), Some(2));

            // Release the app's own references to manual and implicit_back, then front.
            assert_eq!(IDirectDrawSurface4::Release(ctx, manual), 1);
            assert_eq!(IDirectDrawSurface4::Release(ctx, implicit_back), 1);
            assert_eq!(IDirectDrawSurface4::Release(ctx, front), 0);

            assert!(
                surf(manual).is_none(),
                "manually attached extra buffer leaked after front buffer release"
            );
            assert!(lock().surfaces.is_empty());
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}
