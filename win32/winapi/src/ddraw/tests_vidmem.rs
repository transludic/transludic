//! Video memory as Wine's test_create_surface_pitch checks it (dlls/ddraw/tests/ddraw1.c:6990-7010):
//! a surface in video memory lowers GetCaps' dwVidMemFree while it lives and gives it back when
//! released; one in system memory leaves it alone.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_create_surface_pitch

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;
const CAPS: u32 = 0x2400;

fn free(ctx: &mut Context, dd: u32) -> u32 {
    ctx.memory[CAPS..][..380].fill(0);
    ctx.memory.write::<u32>(CAPS, 380);
    assert_eq!(IDirectDraw::GetCaps(ctx, dd, CAPS, 0), DD::OK);
    ctx.memory.read::<u32>(CAPS + 0x40)
}

fn create(ctx: &mut Context, dd: u32, caps: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory
        .write::<[u32; 4]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x1000, 63, 63]);
    ctx.memory
        .write::<[u32; 7]>(DESC + 72, [32, 0x40, 0, 32, 0xff_0000, 0xff00, 0xff]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn video_memory_follows_surfaces() {
    in_own_process(
        concat!(module_path!(), "::video_memory_follows_surfaces"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
                IDirectDrawSurface7::VTABLE = 0x8120;
            }
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11), DD::OK);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<[u32; 2]>(DESC, [108, 0x1]);
            ctx.memory.write::<u32>(DESC + 104, 0x200);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let before = free(ctx, dd);
            // DDSCAPS_VIDEOMEMORY | OFFSCREENPLAIN: less free while it lives (ddraw1.c:7002).
            let v = create(ctx, dd, 0x4000 | 0x40);
            assert!(free(ctx, dd) < before);
            release_surface(ctx, v);
            assert_eq!(free(ctx, dd), before, "given back (ddraw1.c:7010)");
            // DDSCAPS_SYSTEMMEMORY: unchanged (ddraw1.c:6993).
            let s = create(ctx, dd, 0x800 | 0x40);
            assert_eq!(free(ctx, dd), before);
            release_surface(ctx, s);
        },
    );
}
