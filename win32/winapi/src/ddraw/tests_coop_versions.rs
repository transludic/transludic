//! IDirectDraw::SetCooperativeLevel(DDSCL_SETFOCUSWINDOW) alone turns off the IDirectDraw2+
//! mode restore on DDSCL_NORMAL, ported from Wine's dlls/ddraw/tests/ddraw2.c
//! test_coop_level_versions (4736-4744; ddraw4.c 5883, ddraw7.c 5789). Wine:
//! dlls/ddraw/ddraw.c ddraw1_SetCooperativeLevel sets DDRAW_SCL_DDRAW1 on any successful call,
//! and ddraw2+_SetCooperativeLevel then passes restore_mode_on_normal = FALSE.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const IID: u32 = 0x2000;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const SETFOCUSWINDOW: u32 = 0x80;

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn guid(ctx: &mut Context, at: u32, name: &str) {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .unwrap_or_else(|| panic!("no IID {name}"));
    crate::guest::write_bytes(&mut ctx.memory, at, &g);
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
    }
    ctx
}

/// Wine's test_mode_restored: exclusive, an 800x600 mode, DDSCL_NORMAL through IDirectDraw2;
/// whether the mode was put back then (RestoreDisplayMode tidies up after).
fn mode_restored(ctx: &mut Context, dd2: u32) -> bool {
    let before = crate::user32::display_mode();
    assert_eq!(
        IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, EXCLUSIVE_FULLSCREEN),
        DD::OK
    );
    assert_eq!(
        IDirectDraw2::SetDisplayMode(ctx, dd2, 800, 600, 32, 0, 0),
        DD::OK
    );
    assert_eq!(
        IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, NORMAL),
        DD::OK
    );
    let after = crate::user32::display_mode();
    assert_eq!(IDirectDraw2::RestoreDisplayMode(ctx, dd2), DD::OK);
    (before.0, before.1) == (after.0, after.1)
}

/// A new object (IDirectDraw2 from DirectDrawCreate's IDirectDraw), and its IDirectDraw.
fn create(ctx: &mut Context) -> (u32, u32) {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd1 = rd(ctx, OUT);
    guid(ctx, IID, "IID_IDirectDraw2");
    assert_eq!(IDirectDraw::QueryInterface(ctx, dd1, IID, OUT), DD::OK);
    (dd1, rd(ctx, OUT))
}

/// ddraw2.c:4714 (a new object restores) and 4741-4744 (not after IDirectDraw's
/// SetCooperativeLevel(DDSCL_SETFOCUSWINDOW)).
#[test]
fn ddraw1_setfocuswindow_turns_off_the_mode_restore() {
    in_own_process(
        concat!(
            module_path!(),
            "::ddraw1_setfocuswindow_turns_off_the_mode_restore"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_, dd2) = create(ctx);
            assert!(mode_restored(ctx, dd2), "a new object restores the mode");

            let (dd1, dd2) = create(ctx);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd1, HWND, SETFOCUSWINDOW),
                DD::OK
            );
            assert!(
                !mode_restored(ctx, dd2),
                "restored after ddraw1::SetCooperativeLevel(SETFOCUSWINDOW)"
            );
        },
    );
}
