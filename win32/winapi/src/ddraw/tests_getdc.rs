//! A surface's DC is a DIB section of the surface's format: an 8-bit surface's color table is
//! its palette, as Wine's test_palette_gdi (dlls/ddraw/tests/ddraw1.c:8329-8361) has it:
//! GetDIBColorTable answers the 255 entries asked for, the palette's colors.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn eight_bit_surface_dc_has_the_palette_as_its_color_table() {
    in_own_process(
        concat!(
            module_path!(),
            "::eight_bit_surface_dc_has_the_palette_as_its_color_table"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
                IDirectDrawSurface7::VTABLE = 0x8120;
                IDirectDrawPalette::VTABLE = 0x8128;
            }
            let (out, desc, entries, table) = (0x2010, 0x2100, 0x2800, 0x3000);
            assert_eq!(DirectDrawCreate(ctx, 0, out, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(out);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8), DD::OK);
            // 16x16 DDPF_PALETTEINDEXED8 | DDPF_RGB offscreen plain.
            ctx.memory[desc..][..108].fill(0);
            ctx.memory
                .write::<[u32; 4]>(desc, [108, 0x1 | 0x2 | 0x4 | 0x1000, 16, 16]);
            ctx.memory
                .write::<[u32; 4]>(desc + 72, [32, 0x20 | 0x40, 0, 8]);
            ctx.memory.write::<u32>(desc + 104, 0x40);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, desc, out, 0), DD::OK);
            let surface = ctx.memory.read::<u32>(out);
            // Wine's palette_entries: 1 red 1, 2 green 2, 3 blue 3, 4 (0x13, 0x14, 0x15).
            ctx.memory[entries..][..1024].fill(0);
            ctx.memory.write::<[u8; 4]>(entries + 4, [1, 0, 0, 0]);
            ctx.memory.write::<[u8; 4]>(entries + 8, [0, 2, 0, 0]);
            ctx.memory.write::<[u8; 4]>(entries + 12, [0, 0, 3, 0]);
            ctx.memory
                .write::<[u8; 4]>(entries + 16, [0x13, 0x14, 0x15, 0]);
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, entries, out, 0),
                DD::OK
            );
            let palette = ctx.memory.read::<u32>(out);
            assert_eq!(
                IDirectDrawSurface::SetPalette(ctx, surface, palette),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::GetDC(ctx, surface, out), DD::OK);
            let dc = crate::gdi32::HDC::from_raw(ctx.memory.read::<u32>(out));
            let n = crate::gdi32::GetDIBColorTable(ctx, dc, 0, 255, table);
            assert_eq!(n, 255);
            // RGBQUADs (blue, green, red, 0): Wine's expected1.
            let expected: [[u8; 4]; 5] = [
                [0, 0, 0, 0],
                [0, 0, 1, 0],
                [0, 2, 0, 0],
                [3, 0, 0, 0],
                [0x15, 0x14, 0x13, 0],
            ];
            for (i, e) in expected.iter().enumerate() {
                assert_eq!(
                    ctx.memory.read::<[u8; 4]>(table + 4 * i as u32),
                    *e,
                    "entry {i}"
                );
            }
            assert_eq!(
                IDirectDrawSurface::ReleaseDC(ctx, surface, dc.to_raw()),
                DD::OK
            );
        },
    );
}

/// Wine's test_palette_gdi (dlls/ddraw/tests/ddraw1.c:8500-8520): an 8-bit offscreen surface
/// with no palette of its own takes the primary's into its DC (ddraw_surface7_GetDC: the
/// surface's palette, else ddraw->primary's). And the DC's bitmap is over the surface's own
/// memory: DeleteObject of it after ReleaseDC leaves that memory to the surface.
#[test]
fn surface_dc_falls_back_to_the_primary_palette() {
    in_own_process(
        concat!(
            module_path!(),
            "::surface_dc_falls_back_to_the_primary_palette"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
                IDirectDrawSurface7::VTABLE = 0x8120;
                IDirectDrawPalette::VTABLE = 0x8128;
            }
            let (out, desc, entries, table) = (0x2010, 0x2100, 0x2800, 0x3000);
            assert_eq!(DirectDrawCreate(ctx, 0, out, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(out);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11), DD::OK);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            // The primary (8-bit, the display mode's).
            ctx.memory[desc..][..108].fill(0);
            ctx.memory.write::<[u32; 2]>(desc, [108, 0x1]);
            ctx.memory.write::<u32>(desc + 104, 0x200);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, desc, out, 0), DD::OK);
            let primary = ctx.memory.read::<u32>(out);
            // A 16x16 8-bit offscreen plain surface, no palette.
            ctx.memory[desc..][..108].fill(0);
            ctx.memory
                .write::<[u32; 4]>(desc, [108, 0x1 | 0x2 | 0x4 | 0x1000, 16, 16]);
            ctx.memory
                .write::<[u32; 4]>(desc + 72, [32, 0x20 | 0x40, 0, 8]);
            ctx.memory.write::<u32>(desc + 104, 0x40);
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, desc, out, 0), DD::OK);
            let surface = ctx.memory.read::<u32>(out);
            // Wine's palette_entries after its update: 1 red 1, 2 green 2, 3 blue 3,
            // 4 (0x23, 0x24, 0x25).
            ctx.memory[entries..][..1024].fill(0);
            ctx.memory.write::<[u8; 4]>(entries + 4, [1, 0, 0, 0]);
            ctx.memory.write::<[u8; 4]>(entries + 8, [0, 2, 0, 0]);
            ctx.memory.write::<[u8; 4]>(entries + 12, [0, 0, 3, 0]);
            ctx.memory
                .write::<[u8; 4]>(entries + 16, [0x23, 0x24, 0x25, 0]);
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40, entries, out, 0),
                DD::OK
            );
            let palette = ctx.memory.read::<u32>(out);
            assert_eq!(
                IDirectDrawSurface::SetPalette(ctx, primary, palette),
                DD::OK
            );

            assert_eq!(IDirectDrawSurface::GetDC(ctx, surface, out), DD::OK);
            let dc = crate::gdi32::HDC::from_raw(ctx.memory.read::<u32>(out));
            assert_eq!(crate::gdi32::GetDIBColorTable(ctx, dc, 0, 255, table), 255);
            // RGBQUADs (blue, green, red, 0): Wine's expected2.
            let expected: [[u8; 4]; 5] = [
                [0, 0, 0, 0],
                [0, 0, 1, 0],
                [0, 2, 0, 0],
                [3, 0, 0, 0],
                [0x25, 0x24, 0x23, 0],
            ];
            for (i, e) in expected.iter().enumerate() {
                assert_eq!(
                    ctx.memory.read::<[u8; 4]>(table + 4 * i as u32),
                    *e,
                    "entry {i}"
                );
            }
            // OBJ_BITMAP: the DC's bitmap holds the surface's memory without owning it.
            let bitmap = crate::gdi32::GetCurrentObject(ctx, dc, 7);
            assert!(match crate::gdi32::lock().objects.get(bitmap) {
                Some(crate::gdi32::Object::Bitmap(b)) => b.dib && b.foreign_bits,
                _ => false,
            });
            // GetObject's DIBSECTION: biSizeImage 0 for a surface's DC (ddraw7.c:14369).
            let ds = 0x4000;
            assert_eq!(crate::gdi32::GetObjectA(ctx, bitmap, 84, ds), 84);
            assert_eq!(ctx.memory.read::<u32>(ds + 24 + 20), 0, "biSizeImage");
            assert_eq!(ctx.memory.read::<u32>(ds + 24 + 4), 16, "biWidth");
            assert_eq!(
                IDirectDrawSurface::ReleaseDC(ctx, surface, dc.to_raw()),
                DD::OK
            );
        },
    );
}
