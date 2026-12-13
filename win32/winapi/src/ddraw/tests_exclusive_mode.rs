//! Exclusive mode blocks mode setting on other DirectDraw objects (issue 1458), ported from
//! Wine's dlls/ddraw/tests/ddraw1.c test_coop_level_mode_set_multi (4105-4120).
//! Wine: dlls/ddraw/ddraw.c ddraw7_SetDisplayMode (exclusive_ddraw != ddraw ->
//! DDERR_NOEXCLUSIVEMODE).

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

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

fn create(ctx: &mut Context) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

/// ddraw1.c:4120: while one object is DDSCL_EXCLUSIVE, another's SetDisplayMode is
/// DDERR_NOEXCLUSIVEMODE; the exclusive one may still set modes, and once it is released the
/// other one can too.
#[test]
fn exclusive_object_blocks_other_objects_mode_set() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_object_blocks_other_objects_mode_set"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd1 = create(ctx);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd1, 800, 600, 32), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd1, HWND, 0x10 | 0x1), // EXCLUSIVE | FULLSCREEN
                DD::OK
            );
            let dd2 = create(ctx);
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, dd2, 640, 480, 32),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd1, 640, 480, 32), DD::OK);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd2, 640, 480, 32), DD::OK);
        },
    );
}
