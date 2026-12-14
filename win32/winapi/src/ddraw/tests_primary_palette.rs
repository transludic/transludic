//! The primary surface and its palette across a mode change, ported from Wine's
//! dlls/ddraw/tests/ddraw1.c test_primary_palette (6005-6054): releasing a primary's palette to
//! 0 detaches it (Wine: dlls/ddraw/palette.c ddraw_palette_Release), and the primary reports
//! the new display format after SetDisplayMode (Wine: dlls/ddraw/ddraw.c ddraw7_SetDisplayMode,
//! ddrawformat_from_wined3dformat on ddraw->primary).

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const ENTRIES: u32 = 0x2800; // 256 PALETTEENTRYs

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

/// (width, height, dwRGBBitCount) GetSurfaceDesc reports.
fn desc(ctx: &mut Context, s: u32) -> (u32, u32, u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
    (
        rd(ctx, DESC + 12),
        rd(ctx, DESC + 8),
        rd(ctx, DESC + 72 + 12),
    )
}

#[test]
fn primary_palette_release_and_mode_change() {
    in_own_process(
        concat!(module_path!(), "::primary_palette_release_and_mode_change"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1), // EXCLUSIVE | FULLSCREEN
                DD::OK
            );
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
            wr(ctx, DESC + 20, 1);
            wr(ctx, DESC + 104, 0x200 | 0x8 | 0x10); // PRIMARYSURFACE | COMPLEX | FLIP
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let primary = rd(ctx, OUT);
            clear(ctx, ENTRIES, 1024);
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x2, ENTRIES, OUT, 0), // 8BIT | ALLOW256
                DD::OK
            );
            let palette = rd(ctx, OUT);
            assert_eq!(
                IDirectDrawSurface::SetPalette(ctx, primary, palette),
                DD::OK
            );
            // ddraw1.c:6005-6014: the program's two releases free it, and the primary has none.
            assert_eq!(IDirectDrawPalette::Release(ctx, palette), 1);
            assert_eq!(IDirectDrawPalette::Release(ctx, palette), 0);
            assert_eq!(
                IDirectDrawSurface::GetPalette(ctx, primary, OUT),
                DD::ERR_NOPALETTEATTACHED
            );
            assert_eq!(desc(ctx, primary), (640, 480, 8));
            // ddraw1.c:6037/6054: the new mode's format, before and after the failed Restore.
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 32), DD::OK);
            assert_eq!(desc(ctx, primary), (640, 480, 32));
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::ERR_WRONGMODE);
            assert_eq!(desc(ctx, primary), (640, 480, 32));
        },
    );
}

/// Issue 1495 (review of the issue 1490 fix): Lock of the primary before the depth changes
/// describes its 8-bit memory; after SetDisplayMode changed the depth the primary is lost, and
/// its Lock is DDERR_SURFACELOST with the description untouched, as in Windows and Wine
/// (dlls/ddraw/surface.c ddraw_surface_lock_ddsd; issue 1622), while GetSurfaceDesc reports the
/// mode's format.
#[test]
fn lock_after_depth_change_describes_its_memory() {
    in_own_process(
        concat!(
            module_path!(),
            "::lock_after_depth_change_describes_its_memory"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Lock allocates the 640x480 primary's pixels.
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1), // EXCLUSIVE | FULLSCREEN
                DD::OK
            );
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 4, 0x1); // CAPS
            wr(ctx, DESC + 104, 0x200); // PRIMARYSURFACE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let primary = rd(ctx, OUT);
            let lock = |ctx: &mut Context| {
                clear(ctx, DESC, 108);
                wr(ctx, DESC, 108);
                assert_eq!(
                    IDirectDrawSurface::Lock(ctx, primary, 0, DESC, 0x1, 0), // DDLOCK_WAIT
                    DD::OK
                );
                let got = (rd(ctx, DESC + 16), rd(ctx, DESC + 72 + 12));
                assert_eq!(IDirectDrawSurface::Unlock(ctx, primary, 0), DD::OK);
                got
            };
            let (pitch, bits) = lock(ctx);
            assert_eq!(bits, 8);
            assert!(pitch >= 640);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 32), DD::OK);
            assert_eq!(desc(ctx, primary), (640, 480, 32));
            clear(ctx, DESC, 108);
            wr(ctx, DESC, 108);
            wr(ctx, DESC + 36, 0xdead_beef); // lpSurface
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, primary, 0, DESC, 0x1, 0),
                DD::ERR_SURFACELOST
            );
            assert_eq!(rd(ctx, DESC + 36), 0xdead_beef);
            assert_eq!(rd(ctx, DESC + 16), 0);
        },
    );
}
