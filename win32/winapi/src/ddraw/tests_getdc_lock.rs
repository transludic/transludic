//! A surface's DC and its Lock, as Wine's test_getdc (dlls/ddraw/tests/ddraw1.c:11640-11765)
//! has them: while the DC is out, Lock is DDERR_SURFACEBUSY; a Lock before GetDC stays allowed.
//! And the DC's DIBSECTION as Wine's NtGdiDdDDICreateDCFromMemory (dlls/win32u/dib.c) makes it:
//! every 16-bit format BI_BITFIELDS with its masks (X1R5G5B5 too), an 8-bit one with 256
//! colours used and important.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_getdc

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;
const MAP: u32 = 0x2400;
const DS: u32 = 0x4000;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
    crate::user32::create_host_window("t", 640, 480);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawPalette::VTABLE = 0x8128;
    }
    ctx
}

/// A 64x64 offscreen plain surface of `bits` with the given flags and masks.
fn surface(ctx: &mut Context, dd: u32, pf_flags: u32, bits: u32, masks: [u32; 3]) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory
        .write::<[u32; 4]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x1000, 64, 64]);
    ctx.memory
        .write::<[u32; 4]>(DESC + 72, [32, pf_flags, 0, bits]);
    ctx.memory.write::<[u32; 3]>(DESC + 88, masks);
    ctx.memory.write::<u32>(DESC + 104, 0x40);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

/// The DC's bitmap's DIBSECTION, read into DS.
fn dibsection(ctx: &mut Context, dc: u32) {
    let dc = crate::gdi32::HDC::from_raw(dc);
    let bitmap = crate::gdi32::GetCurrentObject(ctx, dc, 7);
    assert_eq!(crate::gdi32::GetObjectA(ctx, bitmap, 84, DS), 84);
}

#[test]
fn lock_is_busy_while_the_dc_is_out() {
    in_own_process(
        concat!(module_path!(), "::lock_is_busy_while_the_dc_is_out"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8), DD::OK);
            let s = surface(ctx, dd, 0x40, 32, [0xff_0000, 0xff00, 0xff]);
            ctx.memory.write::<u32>(MAP, 108);
            // ddraw1.c:11751-11756: GetDC, then Lock: busy; after ReleaseDC, Lock works.
            assert_eq!(IDirectDrawSurface::GetDC(ctx, s, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, s, 0, MAP, 0x1 | 0x10, 0),
                DD::ERR_SURFACEBUSY
            );
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, s, dc), DD::OK);
            // 11758-11769: Lock, then GetDC and ReleaseDC, then Unlock.
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, s, 0, MAP, 0x1 | 0x10, 0),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::GetDC(ctx, s, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, s, dc), DD::OK);
            assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, s, 0, MAP, 0x1 | 0x10, 0),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
        },
    );
}

#[test]
fn surface_dc_dibsection_as_wine() {
    in_own_process(
        concat!(module_path!(), "::surface_dc_dibsection_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8), DD::OK);
            // X1R5G5B5: BI_BITFIELDS (3) and its masks (ddraw1.c:11660-11669).
            let s = surface(ctx, dd, 0x40, 16, [0x7c00, 0x03e0, 0x001f]);
            assert_eq!(IDirectDrawSurface::GetDC(ctx, s, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            dibsection(ctx, dc);
            assert_eq!(ctx.memory.read::<u32>(DS + 24 + 16), 3, "biCompression");
            assert_eq!(
                ctx.memory.read::<[u32; 3]>(DS + 64),
                [0x7c00, 0x03e0, 0x001f]
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(DS + 24 + 32), [0, 0], "colours");
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, s, dc), DD::OK);
            // P8 with a palette: 256 colours used and important (CreateDCFromMemory's table).
            let p8 = surface(ctx, dd, 0x20 | 0x40, 8, [0; 3]);
            ctx.memory[0x3000..][..1024].fill(0);
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, 0x3000, OUT, 0),
                DD::OK
            );
            let palette = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, p8, palette), DD::OK);
            assert_eq!(IDirectDrawSurface::GetDC(ctx, p8, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            dibsection(ctx, dc);
            assert_eq!(
                ctx.memory.read::<u32>(DS + 24 + 16),
                0,
                "biCompression BI_RGB"
            );
            assert_eq!(
                ctx.memory.read::<[u32; 2]>(DS + 24 + 32),
                [256, 256],
                "colours"
            );
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, p8, dc), DD::OK);
        },
    );
}

/// test_palette_gdi (ddraw1.c:8495-8520): an 8-bit surface without a palette takes its own
/// DirectDraw object's primary's palette into its DC (Wine: ddraw->primary), not that of a
/// primary an earlier object left behind.
#[test]
fn palette_fallback_is_this_objects_primary() {
    in_own_process(
        concat!(module_path!(), "::palette_fallback_is_this_objects_primary"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut primary_with = |ctx: &mut Context, entry1: u8| -> u32 {
                assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
                let dd = ctx.memory.read::<u32>(OUT);
                assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11), DD::OK);
                assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
                ctx.memory[DESC..][..108].fill(0);
                ctx.memory.write::<[u32; 2]>(DESC, [108, 0x1]);
                ctx.memory.write::<u32>(DESC + 104, 0x200);
                assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
                let primary = ctx.memory.read::<u32>(OUT);
                ctx.memory[0x3000..][..1024].fill(0);
                ctx.memory.write::<[u8; 4]>(0x3004, [entry1, 0, 0, 0]);
                assert_eq!(
                    IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, 0x3000, OUT, 0),
                    DD::OK
                );
                let palette = ctx.memory.read::<u32>(OUT);
                assert_eq!(
                    IDirectDrawSurface::SetPalette(ctx, primary, palette),
                    DD::OK
                );
                dd
            };
            // An earlier object's primary, never released, entry 1 red 0x77.
            primary_with(ctx, 0x77);
            let dd = primary_with(ctx, 0x01);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory
                .write::<[u32; 4]>(DESC, [108, 0x1 | 0x2 | 0x4, 16, 16]);
            ctx.memory.write::<u32>(DESC + 104, 0x40);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::GetDC(ctx, s, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            let table = 0x5000;
            let n =
                crate::gdi32::GetDIBColorTable(ctx, crate::gdi32::HDC::from_raw(dc), 0, 2, table);
            assert_eq!(n, 2);
            // RGBQUAD (blue, green, red, 0).
            assert_eq!(ctx.memory.read::<[u8; 4]>(table + 4), [0, 0, 1, 0]);
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, s, dc), DD::OK);
        },
    );
}
