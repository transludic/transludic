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
            // Releasing the first leaves the second working.
            assert_eq!(IDirectDraw::Release(ctx, first), 0);
            assert_eq!(surface(ctx, first), DD::ERR_INVALIDOBJECT);
            assert_eq!(surface(ctx, second), DD::OK);
            assert_eq!(IDirectDraw::Release(ctx, second), 0);
        },
    );
}
