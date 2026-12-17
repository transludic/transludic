//! DirectDraw's display mode is user32's, not the window's size (ddmode). Expected values from
//! Wine's dlls/ddraw/tests/ddraw1.c..ddraw7.c test_coop_level_mode_set: exclusive fullscreen
//! puts the window over the mode (WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED), SetDisplayMode
//! moves it to the new mode before WM_DISPLAYCHANGE, the primary made before keeps its size and
//! is lost (IsLost DDERR_SURFACELOST, Restore DDERR_WRONGMODE), and RestoreDisplayMode puts the
//! registry's mode back without resizing the window.

use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process};
use runtime::Context;

const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;
const MODE: u32 = 0x2200;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_DISPLAYCHANGE: u32 = 0x7e;
const DDSCL_EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const DDSCL_NORMAL: u32 = 0x8;

type Log = Rc<RefCell<Vec<(u32, u32, u32, u32)>>>;

/// A heap, the vtables, and a legacy host window (HWND 1, RegisterClass without class windows,
/// as StarCraft's) of 100x100 whose procedure (CALLBACK_4) logs (hwnd, msg, w, l) and, while a
/// DirectDraw object `dd` is set, reads its display mode and the primary's IsLost from inside
/// WM_WINDOWPOSCHANGED and WM_DISPLAYCHANGE (re-entering DirectDraw from its own calls).
fn setup(dd: Rc<RefCell<(u32, u32)>>, seen: Rc<RefCell<Vec<(u32, u32, DD)>>>) -> (Context, Log) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
    }
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            l.borrow_mut().push((a[0], a[1], a[2], a[3]));
            let (ddraw, primary) = *dd.borrow();
            if ddraw != 0 && matches!(a[1], WM_WINDOWPOSCHANGED | WM_DISPLAYCHANGE) {
                ctx.memory.write::<u32>(MODE, 108);
                assert_eq!(IDirectDraw::GetDisplayMode(ctx, ddraw, MODE), DD::OK);
                let lost = if primary != 0 {
                    IDirectDrawSurface::IsLost(ctx, primary)
                } else {
                    DD::OK
                };
                seen.borrow_mut().push((
                    ctx.memory.read::<u32>(MODE + 12),
                    ctx.memory.read::<u32>(MODE + 8),
                    lost,
                ));
            }
            ctx.cpu.regs.eax = 0;
        }))
    });
    // The legacy class (RegisterClassA, THESEUS_CLASS_WINDOWS unset) and its host window.
    let wc: [u32; 10] = [0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, 0];
    ctx.memory.write(0x1_0900, wc);
    crate::user32::RegisterClassA(&mut ctx, crate::Ptr::new(0x1_0900));
    crate::user32::create_host_window("t", 100, 100);
    (ctx, log)
}

fn rect(hwnd: u32) -> crate::RECT {
    crate::user32::fullscreen::window_rect(hwnd).expect("a window")
}

fn primary(ctx: &mut Context, dd: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<[u32; 2]>(DESC, [108, 0x1]); // dwSize, DDSD_CAPS
    ctx.memory.write::<u32>(DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

fn size_of_surface(ctx: &mut Context, s: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(DESC, 108);
    assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, s, DESC), DD::OK);
    (
        ctx.memory.read::<u32>(DESC + 12),
        ctx.memory.read::<u32>(DESC + 8),
    )
}

#[test]
fn exclusive_mode_set_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::exclusive_mode_set_follows_wine"),
        || {
            let dd_cell = Rc::new(RefCell::new((0u32, 0u32)));
            let seen = Rc::new(RefCell::new(Vec::new()));
            let (mut ctx, log) = setup(dd_cell.clone(), seen.clone());
            let ctx = &mut ctx;
            let hwnd = 1;
            assert_eq!(rect(hwnd), crate::RECT::from_size(100, 100));
            let registry = crate::user32::registry_mode();
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);

            // Exclusive fullscreen: the window covers the mode (the registry's here).
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(rect(hwnd), crate::RECT::from_size(registry.0, registry.1));
            let msgs: Vec<u32> = log.borrow().iter().map(|m| m.1).collect();
            assert_eq!(msgs, [WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED]);

            // The primary is the mode's size, not the window's.
            let p = primary(ctx, dd);
            assert_eq!(size_of_surface(ctx, p), (registry.0, registry.1));
            *dd_cell.borrow_mut() = (dd, p);

            // SetDisplayMode: the window moves to the new mode, then WM_DISPLAYCHANGE
            // (bpp, MAKELPARAM(w, h)); the primary is lost and keeps its size.
            log.borrow_mut().clear();
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::OK);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 800, 600, 32), DD::OK);
            let msgs: Vec<(u32, u32)> = log.borrow().iter().map(|m| (m.1, m.2)).collect();
            assert_eq!(
                msgs,
                [
                    (WM_WINDOWPOSCHANGING, 0),
                    (WM_WINDOWPOSCHANGED, 0),
                    (WM_DISPLAYCHANGE, 32)
                ]
            );
            assert_eq!(log.borrow()[2].3, (600 << 16) | 800);
            assert_eq!(rect(hwnd), crate::RECT::from_size(800, 600));
            // Inside the procedure: the new mode, and the primary already lost.
            assert_eq!(
                *seen.borrow(),
                [
                    (800, 600, DD::ERR_SURFACELOST),
                    (800, 600, DD::ERR_SURFACELOST)
                ]
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::ERR_SURFACELOST);
            assert_eq!(size_of_surface(ctx, p), (registry.0, registry.1));
            // Restore doesn't resize it: the old-size primary is DDERR_WRONGMODE.
            assert_eq!(IDirectDrawSurface::Restore(ctx, p), DD::ERR_WRONGMODE);

            // RestoreDisplayMode in exclusive mode (Wine's test_coop_level_mode_set after
            // RestoreDisplayMode: exclusive_messages, the window rect is registry_rect, the
            // primary stays lost): the window takes the registry's mode, then WM_DISPLAYCHANGE.
            *dd_cell.borrow_mut() = (0, 0);
            log.borrow_mut().clear();
            assert_eq!(IDirectDraw::RestoreDisplayMode(ctx, dd), DD::OK);
            let msgs: Vec<u32> = log.borrow().iter().map(|m| m.1).collect();
            assert_eq!(
                msgs,
                [WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, WM_DISPLAYCHANGE]
            );
            assert_eq!(crate::user32::display_mode(), registry);
            assert_eq!(rect(hwnd), crate::RECT::from_size(registry.0, registry.1));
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::ERR_SURFACELOST);
            // The mode matches the primary again: Restore brings it back.
            assert_eq!(IDirectDrawSurface::Restore(ctx, p), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, hwnd, DDSCL_NORMAL),
                DD::OK
            );
        },
    );
}

/// Wine's ddraw1.c test_primary_palette: a primary made in an 8 bpp mode, after a mode of the
/// same size but 32 bpp, is DDERR_WRONGMODE on Restore and stays lost. test_gdi_surface: the GDI
/// surface is this primary, the newest, even with an older one alive. test_palette_alpha: a
/// DDPCAPS_ALPHA palette on a surface that isn't a texture is DDERR_INVALIDSURFACETYPE.
#[test]
fn same_size_other_format_is_wrongmode() {
    in_own_process(
        concat!(module_path!(), "::same_size_other_format_is_wrongmode"),
        || {
            let (mut ctx, _log) = setup(
                Rc::new(RefCell::new((0, 0))),
                Rc::new(RefCell::new(Vec::new())),
            );
            let ctx = &mut ctx;
            unsafe { IDirectDrawPalette::VTABLE = 0x8128 };
            let hwnd = 1;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            // An older primary, left alive.
            let old = primary(ctx, dd);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8), DD::OK);
            let p = primary(ctx, dd);
            assert_eq!(IDirectDraw::GetGDISurface(ctx, dd, OUT), DD::OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), p);
            assert_ne!(p, old);
            IDirectDrawSurface::Release(ctx, p);

            // DDPCAPS_8BIT | ALLOW256 | ALPHA: not on a primary.
            ctx.memory[0x3000..][..1024].fill(0);
            ctx.memory.write::<[u8; 4]>(0x3004, [0xff, 0, 0, 0x42]); // entry 1: red
            assert_eq!(
                IDirectDraw::CreatePalette(ctx, dd, 0x4 | 0x40 | 0x400, 0x3000, OUT, 0),
                DD::OK
            );
            let pal = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDrawSurface::SetPalette(ctx, p, pal),
                DD::ERR_INVALIDSURFACETYPE
            );
            // On a texture it's taken, and the texture's DC is a DIB section with its colours.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<[u32; 4]>(DESC, [108, 0x7, 128, 128]); // CAPS | HEIGHT | WIDTH
            ctx.memory.write::<u32>(DESC + 104, 0x1000); // DDSCAPS_TEXTURE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let tex = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, tex, pal), DD::OK);
            assert_eq!(IDirectDrawSurface::GetDC(ctx, tex, OUT), DD::OK);
            let dc = ctx.memory.read::<u32>(OUT);
            ctx.memory.write::<u32>(0x3400, 0xdead_beef);
            let hdc = crate::gdi32::HDC::from_raw(dc);
            assert_eq!(crate::gdi32::GetDIBColorTable(ctx, hdc, 1, 1, 0x3400), 1);
            // RGBQUAD: blue, green, red, reserved.
            assert_eq!(ctx.memory.read::<[u8; 4]>(0x3400), [0, 0, 0xff, 0]);
            // Its bitmap is a DIBSECTION whose biSizeImage is 0 (ddraw1.c test_getdc; Wine:
            // NtGdiDdDDICreateDCFromMemory).
            let bitmap = crate::gdi32::GetCurrentObject(ctx, hdc, 7); // OBJ_BITMAP
            ctx.memory[0x3500..][..84].fill(0xcc);
            assert_eq!(crate::gdi32::GetObjectA(ctx, bitmap, 84, 0x3500), 84);
            assert_eq!(ctx.memory.read::<u32>(0x3500 + 24), 40); // biSize
            assert_eq!(ctx.memory.read::<u32>(0x3500 + 24 + 20), 0); // biSizeImage
            assert_eq!(IDirectDrawSurface::ReleaseDC(ctx, tex, dc), DD::OK);

            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 32), DD::OK);
            assert_eq!(size_of_surface(ctx, p), (640, 480));
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::ERR_SURFACELOST);
            assert_eq!(IDirectDrawSurface::Restore(ctx, p), DD::ERR_WRONGMODE);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, p), DD::ERR_SURFACELOST);
        },
    );
}

const IID7: u32 = 0x2300;

/// IDirectDraw7 from DirectDrawCreateEx, with the IDirectDraw7, IDirectDrawSurface7 and palette
/// vtables made up.
fn create7(ctx: &mut Context) -> u32 {
    unsafe {
        IDirectDraw7::VTABLE = 0x810c;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawPalette::VTABLE = 0x8128;
    }
    ctx.memory.write::<u32>(IID7, 0x15e6_5ec0);
    ctx.memory.write::<[u16; 2]>(IID7 + 4, [0x3b9c, 0x11d2]);
    ctx.memory
        .write::<[u8; 8]>(IID7 + 8, [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b]);
    assert_eq!(DirectDrawCreateEx(ctx, 0, OUT, IID7, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

fn primary7(ctx: &mut Context, dd7: u32) -> u32 {
    ctx.memory[DESC..][..124].fill(0);
    ctx.memory.write::<[u32; 2]>(DESC, [124, 0x1]); // dwSize, DDSD_CAPS
    ctx.memory.write::<u32>(DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
    assert_eq!(IDirectDraw7::CreateSurface(ctx, dd7, DESC, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

/// Setting the current mode again changes no mode, so no window messages and no
/// WM_DISPLAYCHANGE (Wine: dlls/wined3d/directx.c wined3d_output_set_display_mode, "Skipping
/// redundant mode setting call"), but the surfaces are lost all the same (Wine:
/// ddraw7_SetDisplayMode sets DDRAW_DEVICE_STATE_NOT_RESTORED after any successful set), and
/// RestoreAllSurfaces restores every surface (ddraw7_RestoreAllSurfaces: EnumSurfaces with
/// Restore).
#[test]
fn redundant_mode_set_and_restore_all_surfaces() {
    in_own_process(
        concat!(
            module_path!(),
            "::redundant_mode_set_and_restore_all_surfaces"
        ),
        || {
            let (mut ctx, log) = setup(
                Rc::new(RefCell::new((0, 0))),
                Rc::new(RefCell::new(Vec::new())),
            );
            let ctx = &mut ctx;
            let hwnd = 1;
            let registry = crate::user32::registry_mode();
            let dd7 = create7(ctx);
            assert_eq!(
                IDirectDraw7::SetCooperativeLevel(ctx, dd7, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            let p = primary7(ctx, dd7);
            assert_eq!(IDirectDrawSurface7::IsLost(ctx, p), DD::OK);
            log.borrow_mut().clear();
            assert_eq!(
                IDirectDraw7::SetDisplayMode(ctx, dd7, registry.0, registry.1, 32, 0, 0),
                DD::OK
            );
            assert!(log.borrow().is_empty(), "{:?}", log.borrow());
            assert_eq!(IDirectDrawSurface7::IsLost(ctx, p), DD::ERR_SURFACELOST);
            assert_eq!(IDirectDraw7::RestoreAllSurfaces(ctx, dd7), DD::OK);
            assert_eq!(IDirectDrawSurface7::IsLost(ctx, p), DD::OK);
        },
    );
}

/// The DirectDraw object destroyed by the release of the palette that held it (IDirectDraw7's
/// CreatePalette holds a reference: Wine's ifaceToRelease) restores the mode in that release:
/// WM_DISPLAYCHANGE only, no window resized (Wine: ddraw_destroy -> SetCooperativeLevel(NULL,
/// DDSCL_NORMAL) leaves no swapchain window: device_parent_mode_changed has "Nothing to
/// resize"). A later object's release sends nothing.
#[test]
fn holder_release_sends_its_display_change() {
    in_own_process(
        concat!(module_path!(), "::holder_release_sends_its_display_change"),
        || {
            let (mut ctx, log) = setup(
                Rc::new(RefCell::new((0, 0))),
                Rc::new(RefCell::new(Vec::new())),
            );
            let ctx = &mut ctx;
            let hwnd = 1;
            let registry = crate::user32::registry_mode();
            assert_ne!((registry.0, registry.1), (800, 600));
            let dd7 = create7(ctx);
            assert_eq!(
                IDirectDraw7::SetCooperativeLevel(ctx, dd7, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(
                IDirectDraw7::SetDisplayMode(ctx, dd7, 800, 600, 32, 0, 0),
                DD::OK
            );
            ctx.memory[0x3000..][..1024].fill(0);
            assert_eq!(
                IDirectDraw7::CreatePalette(ctx, dd7, 0x4 | 0x40, 0x3000, OUT, 0),
                DD::OK
            );
            let pal = ctx.memory.read::<u32>(OUT);
            log.borrow_mut().clear();
            // The palette still holds the object: nothing changes.
            assert_eq!(IDirectDraw7::Release(ctx, dd7), 1);
            assert!(log.borrow().is_empty());
            assert_eq!(crate::user32::display_mode(), (800, 600, 32));
            assert_eq!(IDirectDrawPalette::Release(ctx, pal), 0);
            let msgs: Vec<u32> = log.borrow().iter().map(|m| m.1).collect();
            assert_eq!(msgs, [WM_DISPLAYCHANGE]);
            assert_eq!(crate::user32::display_mode(), registry);
            assert_eq!(rect(hwnd), crate::RECT::from_size(800, 600));
            // Nothing is left over for an unrelated object's release.
            log.borrow_mut().clear();
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert!(log.borrow().is_empty());
        },
    );
}

/// The release that destroys the object may come from SetPalette(NULL): the surface's palette
/// goes, and with it the palette's holder reference, the object's last. Its WM_DISPLAYCHANGE goes
/// out in that SetPalette (Wine: ddraw_surface_set_palette releases the old palette, whose
/// ddraw_palette_Release releases ifaceToRelease, ddraw_destroy restoring the mode).
#[test]
fn set_palette_null_sends_the_display_change() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_palette_null_sends_the_display_change"
        ),
        || {
            let (mut ctx, log) = setup(
                Rc::new(RefCell::new((0, 0))),
                Rc::new(RefCell::new(Vec::new())),
            );
            let ctx = &mut ctx;
            let hwnd = 1;
            let registry = crate::user32::registry_mode();
            let dd7 = create7(ctx); // the IID and vtables
            assert_eq!(IDirectDraw7::Release(ctx, dd7), 0);
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID7, OUT), DD::OK);
            let dd7 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, hwnd, DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 800, 600, 8), DD::OK);
            let p = primary(ctx, dd);
            ctx.memory[0x3000..][..1024].fill(0);
            assert_eq!(
                IDirectDraw7::CreatePalette(ctx, dd7, 0x4 | 0x40, 0x3000, OUT, 0),
                DD::OK
            );
            let pal = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, p, pal), DD::OK);
            assert_eq!(IDirectDrawPalette::Release(ctx, pal), 1);
            assert_eq!(IDirectDraw7::Release(ctx, dd7), 1);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            log.borrow_mut().clear();
            assert_eq!(IDirectDrawSurface::SetPalette(ctx, p, 0), DD::OK);
            let msgs: Vec<u32> = log.borrow().iter().map(|m| m.1).collect();
            assert_eq!(msgs, [WM_DISPLAYCHANGE]);
            assert_eq!(crate::user32::display_mode(), registry);
        },
    );
}

/// Wine's ddraw1.c test_window_style (ddraw2/4/7 the same): exclusive fullscreen puts a
/// WS_OVERLAPPEDWINDOW window over the mode and keeps its style (a foreground one is shown and
/// made topmost). Its client rect is the window
/// rect here, as on Wine (whose row is todo_wine), not smaller as on Windows: windows here have
/// no non-client frame (issue 1337, conformance known_regressions; user32's to fix).
#[test]
fn exclusive_fullscreen_keeps_style_client_is_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_fullscreen_keeps_style_client_is_window"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
            }
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
                }))
            });
            // A table window (RegisterClassExA), as Wine's CreateWindowA("static", ...).
            let name = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, name, b"ddstyle\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
            ctx.memory.write(0x1_0900, wcx);
            let _ = crate::user32::RegisterClassExA(ctx, 0x1_0900);
            const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
            let h = crate::user32::CreateWindowExA(
                ctx,
                0,
                crate::Ptr::new(name),
                crate::Ptr::new(0),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                crate::FromABIParam::from_abi(100u32),
                crate::FromABIParam::from_abi(100u32),
                crate::user32::HWND::null(),
                0,
                0x40_0000,
                crate::Ptr::new(0),
            );
            assert!(!h.is_null());
            let registry = crate::user32::registry_mode();
            let fullscreen = crate::RECT::from_size(registry.0, registry.1);

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, h.to_raw(), DDSCL_EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            // The window is the foreground one: shown and topmost, its style otherwise kept
            // (ddraw7.c:2928/2931, after SetForegroundWindow(window); todo_wine on Wine).
            assert_eq!(
                crate::user32::GetWindowLongA(ctx, h, -16),
                // WS_VISIBLE, and the WS_CLIPSIBLINGS CreateWindowEx gives a top-level window.
                WS_OVERLAPPEDWINDOW | 0x1000_0000 | 0x0400_0000
            );
            assert_eq!(crate::user32::GetWindowLongA(ctx, h, -20), 0x108); // WS_EX_TOPMOST | WS_EX_WINDOWEDGE
            // ddraw1.c:2715: the window rect is the mode's.
            assert_eq!(rect(h.to_raw()), fullscreen);
            // ddraw1.c:2718: the client rect isn't the window rect: the WS_OVERLAPPEDWINDOW
            // frame (4 each side, a 19 caption) is taken off it (issue 1337).
            let r = 0x2300;
            assert!(crate::user32::GetClientRect(ctx, h, crate::Ptr::new(r)));
            assert_eq!(
                ctx.memory.read::<crate::RECT>(r),
                crate::RECT::from_size(registry.0 - 8, registry.1 - 27)
            );
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, h.to_raw(), DDSCL_NORMAL),
                DD::OK
            );
        },
    );
}
