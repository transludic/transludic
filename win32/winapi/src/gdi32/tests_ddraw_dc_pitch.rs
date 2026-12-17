//! A surface over the program's memory with a pitch wider than its rows: GDI drawing through its
//! DC steps rows by that pitch (issue 1330). Checks from Wine's test_user_memory_getdc
//! (dlls/ddraw/tests/ddraw7.c:8490-8587; ddraw2.c and ddraw4.c have it too): a 16x16 array
//! described as a 4x8 surface with a 64-byte pitch, BLACKNESS over the surface and WHITENESS
//! on its 2x2 middle leave every byte outside the 4x8 rectangle as it was. Wine's DC is
//! NtGdiDdDDICreateDCFromMemory's (dlls/win32u/dib.c), whose bmWidthBytes is the pitch. (The
//! DC's pitch is ddraw's tests_dc_pitch; this is the drawing: PatBlt through BitBlt's NULL source.)

use crate::ddraw::{
    DD, DirectDrawCreate, IDirectDraw, IDirectDrawPalette, IDirectDrawSurface, IDirectDrawSurface7,
};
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

fn data(ctx: &Context, y: u32, x: u32) -> u32 {
    rd(ctx, DATA + (y * 16 + x) * 4)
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
fn user_memory_dc_steps_rows_by_the_pitch() {
    in_own_process(
        concat!(module_path!(), "::user_memory_dc_steps_rows_by_the_pitch"),
        || {
            const BLACKNESS: u32 = 0x0000_0042;
            const WHITENESS: u32 = 0x00ff_0062;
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

            // ddraw7.c:8526-8545: the array as the surface's memory; WHITENESS on the top half,
            // BLACKNESS on the bottom.
            fill(ctx, DATA, 1024, 0xaa);
            set_desc(ctx, s7, DDSD_LPSURFACE, 0, 0, 0);
            assert_eq!(IDirectDrawSurface7::GetDC(ctx, s7, OUT), DD::OK);
            let dc = crate::gdi32::HDC::from_raw(rd(ctx, OUT));
            let null = crate::gdi32::HDC::from_raw(0);
            assert!(crate::gdi32::BitBlt(
                ctx, dc, 0, 0, 16, 8, null, 0, 0, WHITENESS
            ));
            assert!(crate::gdi32::BitBlt(
                ctx, dc, 0, 8, 16, 8, null, 0, 0, BLACKNESS
            ));
            assert_eq!(IDirectDrawSurface7::ReleaseDC(ctx, s7, dc.to_raw()), DD::OK);
            assert_eq!(data(ctx, 0, 0), 0xffff_ffff);
            assert_eq!(data(ctx, 15, 15), 0);

            // 8547-8587: a 4x8 surface with a 64-byte pitch over the same array.
            set_desc(
                ctx,
                s7,
                DDSD_LPSURFACE | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PITCH,
                8,
                4,
                64,
            );
            fill(ctx, DATA, 1024, 0xaa);
            assert_eq!(IDirectDrawSurface7::GetDC(ctx, s7, OUT), DD::OK);
            let dc = crate::gdi32::HDC::from_raw(rd(ctx, OUT));
            // (NtGdiDdDDICreateDCFromMemory: bmWidthBytes is the pitch.)
            let bitmap = crate::gdi32::GetCurrentObject(ctx, dc, 7);
            assert_eq!(crate::gdi32::GetObjectA(ctx, bitmap, 84, DS), 84);
            assert_eq!(rd(ctx, DS + 12), 64, "bmWidthBytes");
            assert!(crate::gdi32::BitBlt(
                ctx, dc, 0, 0, 4, 8, null, 0, 0, BLACKNESS
            ));
            assert!(crate::gdi32::BitBlt(
                ctx, dc, 1, 1, 2, 2, null, 0, 0, WHITENESS
            ));
            assert_eq!(IDirectDrawSurface7::ReleaseDC(ctx, s7, dc.to_raw()), DD::OK);
            for y in 0..4 {
                for x in 0..4 {
                    let want = if (x == 1 || x == 2) && (y == 1 || y == 2) {
                        0xffff_ffff
                    } else {
                        0
                    };
                    assert_eq!(data(ctx, y, x), want, "position {x}x{y}");
                }
            }
            assert_eq!(data(ctx, 0, 5), 0xaaaa_aaaa, "position 5x0");
            assert_eq!(data(ctx, 7, 3), 0, "position 3x7");
            assert_eq!(data(ctx, 7, 4), 0xaaaa_aaaa, "position 4x7");
            assert_eq!(data(ctx, 8, 0), 0xaaaa_aaaa, "position 0x8");
        },
    );
}
