//! DDBLT_DEPTHFILL writes the Z buffer's memory (issue 1452), ported from Wine's
//! dlls/ddraw/tests/ddraw1.c test_sysmem_depth_fill and test_color_fill ("vidmem zbuffer").
//! Wine: dlls/ddraw/surface.c ddraw_surface_clear (WINED3DCLEAR_ZBUFFER).

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const FX: u32 = 0x2200; // DDBLTFX (100 bytes)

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

/// A 64x64 16-bit Z buffer (DDSD_ZBUFFERBITDEPTH) with `mem` (SYSTEMMEMORY or VIDEOMEMORY).
fn zbuffer16(ctx: &mut Context, dd: u32, mem: u32) -> u32 {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    wr(ctx, DESC + 4, 0x1 | 0x40 | 0x4 | 0x2); // CAPS | ZBUFFERBITDEPTH | WIDTH | HEIGHT
    wr(ctx, DESC + 8, 64);
    wr(ctx, DESC + 12, 64);
    wr(ctx, DESC + 24, 16);
    wr(ctx, DESC + 104, 0x20000 | mem); // DDSCAPS_ZBUFFER
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

/// (lpSurface, lPitch) of a lock.
fn map(ctx: &mut Context, s: u32) -> (u32, u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1, 0), DD::OK);
    let m = (rd(ctx, DESC + 36), rd(ctx, DESC + 16));
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
    m
}

fn depth_fill(ctx: &mut Context, s: u32, depth: u32) {
    const DDBLT_DEPTHFILL: u32 = 0x0200_0000;
    const DDBLT_WAIT: u32 = 0x0100_0000;
    clear(ctx, FX, 100);
    wr(ctx, FX, 100);
    wr(ctx, FX + 80, depth); // dwFillDepth
    assert_eq!(
        IDirectDrawSurface::Blt(ctx, s, 0, 0, 0, DDBLT_DEPTHFILL | DDBLT_WAIT, FX),
        DD::OK
    );
}

fn z(ctx: &Context, (data, pitch): (u32, u32), x: u32, y: u32) -> u16 {
    ctx.memory.read::<u16>(data + y * pitch + 2 * x)
}

/// ddraw1.c:17310-17334: a system-memory Z buffer's memory takes each depth fill.
#[test]
fn sysmem_depth_fill_writes_memory() {
    in_own_process(
        concat!(module_path!(), "::sysmem_depth_fill_writes_memory"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            let s = zbuffer16(ctx, dd, 0x800);
            let m = map(ctx, s);
            ctx.memory.write::<u16>(m.0 + 5 * m.1 + 6, 0x1234);
            depth_fill(ctx, s, 0xffff);
            assert_eq!(z(ctx, m, 3, 5), 0xffff);
            assert_eq!(z(ctx, m, 63, 63), 0xffff);
            depth_fill(ctx, s, 0x8000);
            assert_eq!(z(ctx, m, 3, 5), 0x8000);
            assert_eq!(z(ctx, m, 0, 0), 0x8000);
        },
    );
}

/// ddraw1.c:9956: a video-memory Z buffer filled with 0xbeef reads 0xbeef.
#[test]
fn vidmem_depth_fill_reads_back() {
    in_own_process(
        concat!(module_path!(), "::vidmem_depth_fill_reads_back"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            let s = zbuffer16(ctx, dd, 0x4000);
            let m = map(ctx, s);
            depth_fill(ctx, s, 0xbeef);
            assert_eq!(z(ctx, m, 0, 0), 0xbeef);
            assert_eq!(z(ctx, m, 63, 63), 0xbeef);
        },
    );
}
