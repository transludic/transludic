//! The system palette in an 8-bit display mode (Wine's true-colour display has none, so the
//! expected values follow Microsoft's documentation): GetSystemPaletteEntries answers 256 for a
//! NULL buffer and the entries written otherwise, 0-9 and 246-255 the static colours
//! (DEFAULT_PALETTE's 20) and 10-245 the DirectDraw primary's palette; GetDeviceCaps reports
//! RC_PALETTE, SIZEPALETTE 256, NUMCOLORS and NUMRESERVED 20, BITSPIXEL 8 (GetDeviceCaps docs).

use runtime::Context;

use crate::ddraw::*;
use crate::gdi32::{self, GetDeviceCapsArg, HDC};
use crate::test_util::{context, in_own_process};

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const ENTRIES: u32 = 0x2800; // 256 PALETTEENTRYs for CreatePalette
const SYS: u32 = 0x3000; // GetSystemPaletteEntries' buffer
const DEFPAL: u32 = 0x3800;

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

/// A memory DC's caps: the display's (an unknown DC answers 0).
fn caps(ctx: &mut Context, which: GetDeviceCapsArg) -> i32 {
    let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let caps = gdi32::GetDeviceCaps(ctx, hdc, Ok(which));
    gdi32::DeleteDC(ctx, hdc);
    caps
}

fn sys(ctx: &mut Context, start: u32, count: u32) -> u32 {
    gdi32::GetSystemPaletteEntries(ctx, HDC::null(), start, count, crate::Ptr::new(SYS))
}

/// The program's palette entry i: (i, 255 - i, i / 2), flags 0.
fn program(i: u32) -> u32 {
    i | ((255 - i) << 8) | ((i / 2) << 16)
}

#[test]
fn system_palette_in_an_8bpp_mode() {
    in_own_process(
        concat!(module_path!(), "::system_palette_in_an_8bpp_mode"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // True colour first: no palette.
            assert_eq!(caps(ctx, GetDeviceCapsArg::RASTERCAPS) & 0x100, 0);
            assert_eq!(caps(ctx, GetDeviceCapsArg::SIZEPALETTE), 0);
            assert_eq!(sys(ctx, 0, 0), 0);

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1), // EXCLUSIVE | FULLSCREEN
                DD::OK
            );
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            assert_eq!(crate::user32::display_mode(), (640, 480, 8));
            assert_eq!(caps(ctx, GetDeviceCapsArg::RASTERCAPS) & 0x100, 0x100);
            assert_eq!(caps(ctx, GetDeviceCapsArg::SIZEPALETTE), 256);
            assert_eq!(caps(ctx, GetDeviceCapsArg::NUMRESERVED), 20);
            assert_eq!(caps(ctx, GetDeviceCapsArg::NUMCOLORS), 20);
            assert_eq!(caps(ctx, GetDeviceCapsArg::BITSPIXEL), 8);
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, HDC::null(), 0, 256, crate::Ptr::new(0)),
                256
            );

            let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
            assert_eq!(gdi32::GetPaletteEntries(ctx, stock, 0, 20, DEFPAL), 20);
            let statics = |ctx: &Context, i: u32| {
                let k = if i < 10 { i } else { i - 236 };
                ctx.memory.read::<u32>(DEFPAL + k * 4) & 0x00ff_ffff
            };

            // The primary and its palette.
            for i in 0..108 {
                ctx.memory.write::<u8>(DESC + i, 0);
            }
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1); // DDSD_CAPS
            ctx.memory.write::<u32>(DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let primary = ctx.memory.read::<u32>(OUT);
            // Before a palette is attached, entries 10-245 are black.
            assert_eq!(sys(ctx, 0, 256), 256);
            for i in 0..256u32 {
                let want = if (10..246).contains(&i) {
                    0
                } else {
                    statics(ctx, i)
                };
                assert_eq!(
                    ctx.memory.read::<u32>(SYS + i * 4),
                    want,
                    "no palette, entry {i}"
                );
            }
            for i in 0..256u32 {
                ctx.memory.write::<u32>(ENTRIES + i * 4, program(i));
            }
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4, ENTRIES, OUT, 0), // DDPCAPS_8BIT
                DD::OK
            );
            let palette = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDrawSurface::SetPalette(ctx, primary, palette),
                DD::OK
            );

            assert_eq!(sys(ctx, 0, 256), 256);
            for i in 0..256u32 {
                let want = if (10..246).contains(&i) {
                    program(i)
                } else {
                    statics(ctx, i)
                };
                assert_eq!(ctx.memory.read::<u32>(SYS + i * 4), want, "entry {i}");
            }
            // A range past 255 is cut there; the answer is the entries written.
            assert_eq!(sys(ctx, 250, 20), 6);
            assert_eq!(ctx.memory.read::<u32>(SYS), statics(ctx, 250));
            assert_eq!(sys(ctx, 256, 1), 0);
        },
    );
}
