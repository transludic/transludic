//! A replaced DirectDraw object's last Release tears it down like the current object's (issue
//! 1332): Wine's dlls/ddraw/ddraw.c ddraw_destroy restores the display mode for every object.
//! Wine's ddraw1.c..ddraw7.c test_coop_level_mode_set / test_mode_change expect the registry
//! mode back ("Got unexpected screen size") once the object that set the mode is released, even
//! when another object was made after it.

use super::*;
use crate::test_util::{context_of, in_own_process};

const OUT: u32 = 0x2010;
const DDSCL_EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;

#[test]
fn releasing_a_replaced_object_restores_its_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::releasing_a_replaced_object_restores_its_mode"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
            }
            crate::user32::create_host_window("t", 100, 100);
            let hwnd = 1; // the host window (as tests_display_mode)
            let registry = crate::user32::display_mode();

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let first = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, first, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, first, 800, 600, 32),
                DD::OK
            );
            assert_eq!(crate::user32::display_mode().0, 800);

            // A second object replaces the first as the current one; the first stays alive.
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let second = ctx.memory.read::<u32>(OUT);
            assert_ne!(second, first);
            assert_eq!(crate::user32::display_mode().0, 800);

            assert_eq!(IDirectDraw::Release(ctx, first), 0);
            assert_eq!(crate::user32::display_mode(), registry);
            assert_eq!(IDirectDraw::Release(ctx, second), 0);
            assert_eq!(crate::user32::display_mode(), registry);
        },
    );
}
