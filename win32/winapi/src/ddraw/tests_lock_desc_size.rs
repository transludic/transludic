//! IDirectDrawSurface (v1-3) Lock with a DDSURFACEDESC2-sized description fills all 124 bytes
//! (issue 1454), ported from Wine's dlls/ddraw/tests/ddraw1.c test_surface_desc_size (Lock
//! part): dwTextureStage reads 0 for dwSize 124 and is untouched for dwSize 108; dwSize and the
//! byte after the structure are kept.

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // up to 125 bytes

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn clear(ctx: &mut Context, at: u32, len: u32) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(0);
    }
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

/// ddraw1.c:12639 (there 128x128; 32x32 fits the test heap): offscreenplain, Lock through IDirectDrawSurface with dwSize 108
/// and 124.
#[test]
fn v1_lock_fills_a_desc2_sized_description() {
    in_own_process(
        concat!(module_path!(), "::v1_lock_fills_a_desc2_sized_description"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x2 | 0x4); // CAPS | HEIGHT | WIDTH
            wr(ctx, DESC + 8, 32);
            wr(ctx, DESC + 12, 32);
            wr(ctx, DESC + 104, 0x40); // DDSCAPS_OFFSCREENPLAIN
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s = rd(ctx, OUT);
            for (size, stage) in [(108u32, 0xdead_beefu32), (124, 0)] {
                clear(ctx, DESC, 128);
                wr(ctx, DESC, size);
                wr(ctx, DESC + 120, 0xdead_beef); // dwTextureStage
                ctx.memory.write::<u8>(DESC + 124, 0xef);
                assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0, 0), DD::OK);
                assert_eq!(rd(ctx, DESC), size, "dwSize kept");
                assert_eq!(ctx.memory.read::<u8>(DESC + 124), 0xef, "size {size}");
                assert_eq!(rd(ctx, DESC + 8), 32, "height, size {size}");
                assert_eq!(rd(ctx, DESC + 12), 32, "width, size {size}");
                assert_eq!(rd(ctx, DESC + 120), stage, "texture stage, size {size}");
                assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
            }
        },
    );
}
