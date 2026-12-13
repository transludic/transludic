//! A second DirectDraw object made while the first is alive (Wine's ddraw2.c
//! test_multiple_devices): the first stays callable. It used to be replaced outright, so its
//! CreateSurface answered DDERR_INVALIDOBJECT and the test then called through the NULL
//! surface it got (the d3dlegacy conformance crash, "jmp to unknown addr 0").

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;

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

/// A 16x16 RGB565 system-memory offscreen surface of `dd`.
fn surface(ctx: &mut Context, dd: u32) -> DD {
    for i in 0..27u32 {
        ctx.memory.write::<u32>(DESC + 4 * i, 0);
    }
    let w = |ctx: &mut Context, at: u32, v: u32| ctx.memory.write::<u32>(DESC + at, v);
    w(ctx, 0, 108);
    w(ctx, 4, 0x1 | 0x2 | 0x4 | 0x1000);
    w(ctx, 8, 16);
    w(ctx, 12, 16);
    w(ctx, 72, 32);
    w(ctx, 76, 0x40);
    w(ctx, 84, 16);
    w(ctx, 88, 0xf800);
    w(ctx, 92, 0x07e0);
    w(ctx, 96, 0x001f);
    w(ctx, 104, 0x40 | 0x800);
    IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0)
}

#[test]
fn first_object_outlives_a_second() {
    in_own_process(
        concat!(module_path!(), "::first_object_outlives_a_second"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let first = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, first, HWND, 8),
                DD::OK
            );
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let second = ctx.memory.read::<u32>(OUT);
            assert_ne!(first, second);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, second, HWND, 8),
                DD::OK
            );
            // Both objects answer, with their own reference counts.
            assert_eq!(surface(ctx, first), DD::OK);
            assert_eq!(surface(ctx, second), DD::OK);
            assert_eq!(IDirectDraw::AddRef(ctx, first), 2);
            assert_eq!(IDirectDraw::Release(ctx, first), 1);
            // QueryInterface answers each object's own interface and count.
            const IID: u32 = 0x2400;
            const OUT4: u32 = 0x2410;
            // IID_IDirectDraw4 {9c59509a-39bd-11d1-8c4a-00c04fd930c5}
            let iid4: [u8; 16] = [
                0x9a, 0x50, 0x59, 0x9c, 0xbd, 0x39, 0xd1, 0x11, 0x8c, 0x4a, 0x00, 0xc0, 0x4f, 0xd9,
                0x30, 0xc5,
            ];
            assert!(crate::guest::write_bytes(&mut ctx.memory, IID, &iid4));
            assert_eq!(IDirectDraw::QueryInterface(ctx, first, IID, OUT4), DD::OK);
            let first4 = ctx.memory.read::<u32>(OUT4);
            assert_eq!(IDirectDraw::QueryInterface(ctx, second, IID, OUT4), DD::OK);
            let second4 = ctx.memory.read::<u32>(OUT4);
            assert_ne!(first4, second4);
            assert_eq!(IDirectDraw4::Release(ctx, second4), 0);
            assert_eq!(IDirectDraw4::Release(ctx, first4), 0);
            assert_eq!(IDirectDraw::AddRef(ctx, first), 2);
            assert_eq!(IDirectDraw::Release(ctx, first), 1);
            // Releasing the first leaves the second working.
            assert_eq!(IDirectDraw::Release(ctx, first), 0);
            // (A released object: DDERR_INVALIDOBJECT is our convention; Windows would read
            // freed memory.)
            assert_eq!(surface(ctx, first), DD::ERR_INVALIDOBJECT);
            assert_eq!(surface(ctx, second), DD::OK);
            assert_eq!(IDirectDraw::Release(ctx, second), 0);
        },
    );
}

/// A primary surface of `dd` (DDSD_CAPS, DDSCAPS_PRIMARYSURFACE), its address in OUT.
fn primary(ctx: &mut Context, dd: u32) -> DD {
    for i in 0..27u32 {
        ctx.memory.write::<u32>(DESC + 4 * i, 0);
    }
    ctx.memory.write::<u32>(DESC, 108);
    ctx.memory.write::<u32>(DESC + 4, 0x1);
    ctx.memory.write::<u32>(DESC + 104, 0x200);
    IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0)
}

/// GetGDISurface answers the calling object's own primary (Wine: dlls/ddraw/ddraw.c
/// ddraw7_GetGDISurface, ddraw->gdi_surface), never another live object's: with two primaries
/// alive the answer used to be whichever the surface map yielded first (issue 1278; Wine's
/// ddraw2.c test_gdi_surface after an earlier test left an object alive).
#[test]
fn gdi_surface_is_the_callers_primary() {
    in_own_process(
        concat!(module_path!(), "::gdi_surface_is_the_callers_primary"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut objects = Vec::new();
            for _ in 0..2 {
                assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
                let dd = ctx.memory.read::<u32>(OUT);
                assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
                // No primary yet: DDERR_NOTFOUND, even with another object's primary alive.
                assert_eq!(IDirectDraw::GetGDISurface(ctx, dd, OUT), DD::ERR_NOTFOUND);
                assert_eq!(IDirectDraw::FlipToGDISurface(ctx, dd), DD::ERR_NOTFOUND);
                assert_eq!(primary(ctx, dd), DD::OK);
                objects.push((dd, ctx.memory.read::<u32>(OUT)));
            }
            for &(dd, prim) in &objects {
                assert_eq!(IDirectDraw::GetGDISurface(ctx, dd, OUT), DD::OK);
                assert_eq!(ctx.memory.read::<u32>(OUT), prim, "object {dd:#x}");
                // A primary without back buffers isn't flippable (Wine: ddraw.c
                // ddraw7_FlipToGDISurface; ddraw7.c test_gdi_surface, line 17906).
                assert_eq!(
                    IDirectDraw::FlipToGDISurface(ctx, dd),
                    DD::ERR_NOTFLIPPABLE,
                    "object {dd:#x}"
                );
            }
        },
    );
}

/// FlipToGDISurface of a flipping primary is DD_OK: the GDI surface is the chain's front
/// buffer (Wine: dlls/ddraw/ddraw.c ddraw7_FlipToGDISurface, DDSCAPS_FRONTBUFFER), before and
/// after a Flip; a plain primary is DDERR_NOTFLIPPABLE (above).
#[test]
fn flip_to_gdi_surface_of_a_flipping_primary() {
    in_own_process(
        concat!(
            module_path!(),
            "::flip_to_gdi_surface_of_a_flipping_primary"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1), // EXCLUSIVE | FULLSCREEN
                DD::OK
            );
            for i in 0..27u32 {
                ctx.memory.write::<u32>(DESC + 4 * i, 0);
            }
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
            ctx.memory.write::<u32>(DESC + 20, 1);
            ctx.memory.write::<u32>(DESC + 104, 0x200 | 0x8 | 0x10); // PRIMARYSURFACE | COMPLEX | FLIP
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let primary = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::FlipToGDISurface(ctx, dd), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 0), DD::OK);
            assert_eq!(IDirectDraw::FlipToGDISurface(ctx, dd), DD::OK);
        },
    );
}

/// Wine's ddraw1.c test_coop_level_mode_set_multi, lines 4080-4103 (issue 1567): while the
/// second object is exclusive, releasing the first (which set a mode too) leaves the second's
/// mode (ddraw_destroy -> RestoreDisplayMode is DDERR_NOEXCLUSIVEMODE); releasing the second
/// restores the registry's. The registry mode isn't 640x480, so a wrong restore shows.
#[test]
fn release_keeps_another_exclusive_objects_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::release_keeps_another_exclusive_objects_mode"
        ),
        || {
            let ctx = &mut setup();
            let (rw, rh, _) = crate::user32::registry_mode();
            assert_ne!((rw, rh), (640, 480));
            let screen = || {
                let (w, h, _) = crate::user32::display_mode();
                (w, h)
            };
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let first = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, first, 800, 600, 32),
                DD::OK
            );
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let second = ctx.memory.read::<u32>(OUT);
            assert_ne!(first, second);
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, second, 640, 480, 32),
                DD::OK
            );
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, second, HWND, 0x11),
                DD::OK
            );
            assert_eq!(
                screen(),
                (640, 480),
                "after the exclusive SetCooperativeLevel"
            );
            // RestoreDisplayMode on the first: another object is exclusive.
            assert_eq!(
                IDirectDraw::RestoreDisplayMode(ctx, first),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(screen(), (640, 480), "after the refused RestoreDisplayMode");
            // ddraw1.c:4120: exclusive mode blocks mode setting on the other object.
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, first, 800, 600, 32),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(screen(), (640, 480), "after the refused SetDisplayMode");
            assert_eq!(IDirectDraw::Release(ctx, first), 0);
            assert_eq!(screen(), (640, 480)); // ddraw1.c:4095
            assert_eq!(IDirectDraw::Release(ctx, second), 0);
            assert_eq!(screen(), (rw, rh)); // ddraw1.c:4103
        },
    );
}
