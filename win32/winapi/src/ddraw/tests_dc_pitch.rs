//! A surface over the program's memory with a pitch wider than its rows: its DC's bitmap has
//! that pitch as bmWidthBytes (issue 1330). From Wine's test_user_memory_getdc
//! (dlls/ddraw/tests/ddraw7.c:8490-8587): a 16x16 array described as a 4x8 surface with a
//! 64-byte pitch. Wine's DC is NtGdiDdDDICreateDCFromMemory's (dlls/win32u/dib.c), whose
//! bmWidthBytes is desc->Pitch, and GDI steps rows by it (gdi32's tests_ddraw_dc_pitch draws).

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const IID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC(2)
const DS: u32 = 0x2200; // DIBSECTION
const DATA: u32 = 0x3000; // unsigned int data[16][16]

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn fill(ctx: &mut Context, at: u32, len: u32, b: u8) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(b);
    }
}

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

/// SetSurfaceDesc of a DDSURFACEDESC2 with `flags`, `height`, `width`, `pitch` and DATA.
fn set_desc(ctx: &mut Context, s7: u32, flags: u32, height: u32, width: u32, pitch: u32) {
    fill(ctx, DESC, 124, 0);
    wr(ctx, DESC, 124);
    wr(ctx, DESC + 4, flags);
    wr(ctx, DESC + 8, height);
    wr(ctx, DESC + 12, width);
    wr(ctx, DESC + 16, pitch);
    wr(ctx, DESC + 36, DATA);
    assert_eq!(
        IDirectDrawSurface7::SetSurfaceDesc(ctx, s7, DESC, 0),
        DD::OK
    );
}

#[test]
fn user_memory_dc_has_the_pitch() {
    in_own_process(
        concat!(module_path!(), "::user_memory_dc_has_the_pitch"),
        || {
            const DDSD_HEIGHT: u32 = 0x2;
            const DDSD_WIDTH: u32 = 0x4;
            const DDSD_PITCH: u32 = 0x8;
            const DDSD_LPSURFACE: u32 = 0x800;
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 8), DD::OK);
            // A 16x16 X8R8G8B8 system-memory offscreen surface.
            fill(ctx, DESC, 108, 0);
            ctx.memory
                .write::<[u32; 4]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x1000, 16, 16]);
            ctx.memory.write::<[u32; 4]>(DESC + 72, [32, 0x40, 0, 32]);
            ctx.memory
                .write::<[u32; 3]>(DESC + 88, [0xff_0000, 0xff00, 0xff]);
            wr(ctx, DESC + 104, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let s = rd(ctx, OUT);
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDrawSurface7")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDrawSurface7");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(IDirectDrawSurface::QueryInterface(ctx, s, IID, OUT), DD::OK);
            let s7 = rd(ctx, OUT);
            for (flags, height, width, pitch, want) in [
                // ddraw7.c:8526-8530: the array as its memory, 16 pixels a row: 64 bytes.
                (DDSD_LPSURFACE, 0, 0, 0, 64),
                // 8547-8553: 4x8 with a 64-byte pitch: 64, not the 16 of a 4-pixel row.
                (
                    DDSD_LPSURFACE | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PITCH,
                    8,
                    4,
                    64,
                    64,
                ),
            ] {
                set_desc(ctx, s7, flags, height, width, pitch);
                assert_eq!(IDirectDrawSurface7::GetDC(ctx, s7, OUT), DD::OK);
                let dc = crate::gdi32::HDC::from_raw(rd(ctx, OUT));
                let bitmap = crate::gdi32::GetCurrentObject(ctx, dc, 7);
                assert_eq!(crate::gdi32::GetObjectA(ctx, bitmap, 84, DS), 84);
                assert_eq!(
                    rd(ctx, DS + 4),
                    if width == 0 { 16 } else { width },
                    "bmWidth"
                );
                assert_eq!(rd(ctx, DS + 12), want, "bmWidthBytes");
                assert_eq!(rd(ctx, DS + 20), DATA, "bmBits");
                assert_eq!(IDirectDrawSurface7::ReleaseDC(ctx, s7, dc.to_raw()), DD::OK);
            }
        },
    );
}
