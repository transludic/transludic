//! IDirectDrawClipper::Release through a clipper whose vtable pointer was overwritten returns 0
//! and keeps the clipper (issue 1491), ported from Wine's dlls/ddraw/tests/ddraw1.c
//! test_clipper_refcount ("Clipper methods work with a broken vtable, with the exception of
//! Release"): Windows gives 2 for the AddRef, 0 for that Release, then 1 for a Release with the
//! vtable restored.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const OUT: u32 = 0x2010;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::user32::create_host_window("t", 640, 480);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw2::VTABLE = 0x8104;
        IDirectDraw4::VTABLE = 0x8108;
        IDirectDraw7::VTABLE = 0x810c;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface2::VTABLE = 0x8114;
        IDirectDrawSurface3::VTABLE = 0x8118;
        IDirectDrawSurface4::VTABLE = 0x811c;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawGammaControl::VTABLE = 0x8124;
        IDirectDrawPalette::VTABLE = 0x8128;
        IDirectDrawClipper::VTABLE = 0x812c;
    }
    ctx
}

#[test]
fn release_through_a_broken_vtable_keeps_the_clipper() {
    in_own_process(
        concat!(
            module_path!(),
            "::release_through_a_broken_vtable_keeps_the_clipper"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreateClipper(ctx, 0, OUT, 0), DD::OK);
            let clipper = ctx.memory.read::<u32>(OUT);
            let vtbl = ctx.memory.read::<u32>(clipper);
            ctx.memory.write::<u32>(clipper, 0xdead_beef);
            assert_eq!(IDirectDrawClipper::AddRef(ctx, clipper), 2);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 0);
            ctx.memory.write::<u32>(clipper, vtbl);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 1);
            assert_eq!(IDirectDrawClipper::Release(ctx, clipper), 0);
        },
    );
}
