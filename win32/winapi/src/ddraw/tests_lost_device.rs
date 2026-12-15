//! Lost surfaces as Wine's dlls/ddraw/tests/ddraw7.c test_lost_device and ddraw1.c test_flip
//! check them (issue 1580): entering exclusive mode (again, or on another window) loses the
//! surfaces (Wine: ddraw_set_cooperative_level, exclusive_window; Windows also on the same window
//! after a non-exclusive level, ddraw1.c:5516); a lost surface's Flip and GetAttachedSurface are
//! DDERR_SURFACELOST (ddraw_surface1_Flip, ddraw_surface7_GetAttachedSurface); while the
//! exclusive window is deactivated Restore is DDERR_WRONGMODE (ddraw_surface7_Restore).
// provenance: wine-informed dlls/ddraw/tests/ddraw7.c test_lost_device

use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, ON_CALLBACK, context_of, in_own_process},
    user32::{CreateWindowExA, HWND, RegisterClassExA},
};
use runtime::Context;

const OUT: u32 = 0x2010;
const CAPS: u32 = 0x2080;
const DESC: u32 = 0x2100;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const TEST_PROC: u32 = CALLBACK_4;
const HOOK: u32 = CALLBACK_A;

pub(super) fn setup(dll: &str) -> (Context, u32) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::register_export(dll, focus_window::EXPORT, HOOK);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
    }
    let log: Rc<RefCell<Vec<(u32, u32, u32)>>> = Rc::default();
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            // HOOK (a five-argument callback) stands for ddraw's procedure, which takes four:
            // messages user32 sends the subclassed window (SetCooperativeLevel's activation)
            // must not pop a fifth. Only the program's procedure is logged.
            if addr == HOOK {
                ctx.cpu.regs.esp -= 4;
            } else {
                l.borrow_mut().push((addr, a[0], a[1]));
            }
            ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
        }))
    });
    let name = 0x1_0400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"ddraw_test_wndproc_wc\0");
    let wcx: [u32; 12] = [48, 0, TEST_PROC, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(0x1_0900, wcx);
    let _ = RegisterClassExA(&mut ctx, 0x1_0900);
    let hwnd = CreateWindowExA(
        &mut ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        0x0100_0000 | 0x00c0_0000, // WS_MAXIMIZE | WS_CAPTION
        0,
        0,
        FromABIParam::from_abi(640),
        FromABIParam::from_abi(480),
        HWND::null(),
        0,
        0,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    (ctx, hwnd.to_raw())
}

/// An exclusive DirectDraw object on the test window with a primary flip chain of one back
/// buffer.
fn exclusive_flip_chain() -> (Context, u32, u32, u32) {
    let (mut ctx, w) = setup("ddraw");
    let ctx_ = &mut ctx;
    assert_eq!(DirectDrawCreate(ctx_, 0, OUT, 0), DD::OK);
    let dd = ctx_.memory.read::<u32>(OUT);
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(ctx_, dd, w, EXCLUSIVE_FULLSCREEN),
        DD::OK
    );
    ctx_.memory[DESC..][..108].fill(0);
    ctx_.memory.write::<u32>(DESC, 108);
    ctx_.memory.write::<u32>(DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
    ctx_.memory.write::<u32>(DESC + 20, 1);
    ctx_.memory.write::<u32>(DESC + 104, 0x200 | 0x8 | 0x10); // PRIMARYSURFACE | COMPLEX | FLIP
    assert_eq!(IDirectDraw::CreateSurface(ctx_, dd, DESC, OUT, 0), DD::OK);
    let primary = ctx_.memory.read::<u32>(OUT);
    (ctx, dd, w, primary)
}

/// ddraw1.c test_flip 5503-5516 and ddraw7.c test_lost_device 10867-10877: a non-exclusive level
/// keeps the surfaces, entering exclusive mode again loses them; Flip and GetAttachedSurface of
/// the lost primary are DDERR_SURFACELOST until Restore.
#[test]
fn entering_exclusive_mode_loses_the_surfaces() {
    in_own_process(
        concat!(
            module_path!(),
            "::entering_exclusive_mode_loses_the_surfaces"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            // Exclusive again on the same window, still exclusive: nothing is lost.
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, NORMAL | 0x1),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_SURFACELOST
            );
            ctx.memory.write::<u32>(CAPS, 0x4); // DDSCAPS_BACKBUFFER
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, primary, CAPS, OUT),
                DD::ERR_SURFACELOST
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, primary, CAPS, OUT),
                DD::OK
            );
        },
    );
}

/// ddraw7.c test_lost_device 10736-10777: while the exclusive window is deactivated the primary
/// is lost, Flip is DDERR_SURFACELOST and Restore DDERR_WRONGMODE; after the activation the
/// surface stays lost until Restore, which then works.
#[test]
fn deactivated_device_restore_is_wrongmode() {
    in_own_process(
        concat!(module_path!(), "::deactivated_device_restore_is_wrongmode"),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            // SetForegroundWindow(another window): the window is no longer the foreground one
            // (else a Restore would succeed: ddraw_update_lost_surfaces' foreground workaround).
            let desktop = HWND::from_raw(crate::user32::DESKTOP_HWND);
            assert!(crate::user32::SetForegroundWindow(ctx, desktop));
            DDrawWindowProc(ctx, w, 0x001c, 0, 0); // WM_ACTIVATEAPP(FALSE)
            assert_eq!(
                crate::ddraw::methods::test_cooperative_level(dd),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_SURFACELOST
            );
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::ERR_WRONGMODE);
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert!(crate::user32::SetForegroundWindow(ctx, HWND::from_raw(w)));
            DDrawWindowProc(ctx, w, 0x001c, 1, 0); // WM_ACTIVATEAPP(TRUE)
            assert_eq!(crate::ddraw::methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_SURFACELOST
            );
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
        },
    );
}

/// The host page's focus loss (user32's host_focus: WM_ACTIVATEAPP(FALSE) naming another
/// application's thread, OTHER_APP_THREAD) keeps the exclusive mode: no other application takes
/// the screen, the game's frame stays in the page. The Curse of Monkey Island demo locks its
/// primary every frame, restores it once on DDERR_SURFACELOST, and exits on the Restore's
/// DDERR_WRONGMODE (deusex-web issue 1858: it quit 3 s after every page blur). The return
/// (WM_ACTIVATEAPP(TRUE)) changes nothing either; a program's own deactivation still loses the
/// device (deactivated_device_restore_is_wrongmode).
#[test]
fn host_focus_loss_keeps_the_exclusive_device() {
    in_own_process(
        concat!(
            module_path!(),
            "::host_focus_loss_keeps_the_exclusive_device"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            let mode = crate::user32::display_mode();
            let desktop = HWND::from_raw(crate::user32::DESKTOP_HWND);
            assert!(crate::user32::SetForegroundWindow(ctx, desktop));
            let other_app = crate::user32::OTHER_APP_THREAD;
            DDrawWindowProc(ctx, w, 0x001c, 0, other_app); // WM_ACTIVATEAPP(FALSE), host
            assert_eq!(crate::ddraw::methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            assert_eq!(crate::user32::display_mode(), mode, "the mode stays");
            assert!(
                !crate::user32::IsIconic(ctx, HWND::from_raw(w)),
                "not minimized"
            );
            assert!(crate::user32::SetForegroundWindow(ctx, HWND::from_raw(w)));
            DDrawWindowProc(ctx, w, 0x001c, 1, 0); // WM_ACTIVATEAPP(TRUE), host
            assert_eq!(crate::ddraw::methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            // A later deactivation of the program's own (another of its windows, a test's
            // SetForegroundWindow) still loses it, as on Windows.
            assert!(crate::user32::SetForegroundWindow(ctx, desktop));
            DDrawWindowProc(ctx, w, 0x001c, 0, 0);
            assert_eq!(
                crate::ddraw::methods::test_cooperative_level(dd),
                DD::ERR_NOEXCLUSIVEMODE
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
        },
    );
}

/// The same through user32: the host's Deactivate and Activate, delivered in PeekMessage, reach
/// ddraw's procedure (the subclassed window's, which passes them on), and the device stays (issue
/// 1858).
#[test]
fn host_deactivate_and_activate_keep_the_exclusive_device() {
    in_own_process(
        concat!(
            module_path!(),
            "::host_deactivate_and_activate_keep_the_exclusive_device"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            // HOOK is ddraw's procedure here: run it (it passes each message on to TEST_PROC).
            let heard: Rc<RefCell<Vec<(u32, u32)>>> = Rc::default();
            let h = heard.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                    // (The program's procedure runs inside, while test_util has the callback
                    // out: what ddraw's procedure heard, and passed on, is logged.)
                    if addr == HOOK {
                        h.borrow_mut().push((a[1], a[2]));
                        let r = focus_window::window_proc(ctx, a[0], a[1], a[2], a[3]);
                        ctx.cpu.regs.esp -= 4;
                        ctx.cpu.regs.eax = r;
                    } else {
                        ctx.cpu.regs.eax = 0;
                    }
                }))
            });
            // (Bounded: a window keeps answering WM_PAINT.)
            let pump = |ctx: &mut Context| {
                for _ in 0..16 {
                    if !crate::user32::PeekMessageA(ctx, Ptr::new(0x2400), HWND::null(), 0, 0, 1) {
                        break;
                    }
                }
            };
            crate::user32::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert_eq!(crate::ddraw::methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            assert!(
                !crate::user32::IsIconic(ctx, HWND::from_raw(w)),
                "not minimized"
            );
            crate::user32::inject_host(host::Message::Activate);
            pump(ctx);
            assert_eq!(crate::ddraw::methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            // The window heard both: WM_ACTIVATEAPP(FALSE), then WM_ACTIVATEAPP(TRUE).
            let app: Vec<u32> = heard
                .borrow()
                .iter()
                .filter(|m| m.0 == 0x001c)
                .map(|m| m.1)
                .collect();
            assert_eq!(app, [0, 1], "{:x?}", heard.borrow());
            // The exit report's message ring holds a message through ddraw's procedure once, not
            // once for ddraw's and again for the program's (issue 1858).
            crate::user32::call_wndproc(ctx, HOOK, w, 0x8123, 7, 9);
            let ring = crate::user32::recent_messages_json();
            assert_eq!(ring.matches(" 0x8123 0x7 0x9").count(), 1, "{ring}");
        },
    );
}

/// ddraw1.c test_cross_device_blt 11455-11480 (issue 1582): an exclusive object's primary flips
/// while a second, non-exclusive object exists (Flip asks the surface's own object), and a new
/// surface reads as zeros.
#[test]
fn flip_asks_the_surfaces_own_object_and_new_surfaces_are_zero() {
    in_own_process(
        concat!(
            module_path!(),
            "::flip_asks_the_surfaces_own_object_and_new_surfaces_are_zero"
        ),
        || {
            let (mut ctx, _dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd2, w, NORMAL),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);

            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory
                .write::<[u32; 3]>(DESC + 4, [0x1 | 0x2 | 0x4, 4, 4]);
            ctx.memory.write::<u32>(DESC + 104, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
            let s = ctx.memory.read::<u32>(OUT);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 0x1, 0), DD::OK);
            let (bits, pitch) = (
                ctx.memory.read::<u32>(DESC + 36),
                ctx.memory.read::<u32>(DESC + 16),
            );
            for y in 0..4 {
                for x in 0..pitch {
                    assert_eq!(ctx.memory.read::<u8>(bits + y * pitch + x), 0, "({x},{y})");
                }
            }
            assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
        },
    );
}

/// ddraw7.c test_lost_device 10867-10877 with a second, later object alive (the older one is
/// exclusive and no longer the current one): re-entering exclusive mode loses the older object's
/// surfaces only, and Restore of its primary accounts for its own mode change (Wine:
/// ddraw_update_lost_surfaces(surface->ddraw)), so Flip works again. The newer object's surface
/// is not lost.
#[test]
fn older_exclusive_objects_restore_clears_its_own_change() {
    in_own_process(
        concat!(
            module_path!(),
            "::older_exclusive_objects_restore_clears_its_own_change"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd2, w, NORMAL),
                DD::OK
            );
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory
                .write::<[u32; 3]>(DESC + 4, [0x1 | 0x2 | 0x4, 4, 4]);
            ctx.memory.write::<u32>(DESC + 104, 0x40); // OFFSCREENPLAIN (video memory)
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
            let other = ctx.memory.read::<u32>(OUT);

            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, NORMAL | 0x1),
                DD::OK
            );
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, other), DD::OK);
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_SURFACELOST
            );
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, other), DD::OK);
        },
    );
}

/// ddraw7.c test_coop_level_mode_set exclusive_focus_loss_messages (3245-3259, test_proc 822):
/// on the exclusive window's deactivation the display mode is restored (WM_WINDOWPOSCHANGING ..
/// WM_DISPLAYCHANGE) while TestCooperativeLevel is still DD_OK; the device is lost only after
/// that (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_activate: wined3d_restore_display_modes,
/// then device_parent_activate(FALSE), then ShowWindow(SW_MINIMIZE)). The restore's
/// WM_DISPLAYCHANGE reaches device_process_message first (wined3d/device.c:5691-5694), whose
/// device_parent_mode_changed marks the surfaces NOT_RESTORED (ddraw.c:5036-5040) before the
/// program's handler runs: there IsLost is already DDERR_SURFACELOST.
#[test]
fn deactivation_restores_the_mode_before_the_device_is_lost() {
    in_own_process(
        concat!(
            module_path!(),
            "::deactivation_restores_the_mode_before_the_device_is_lost"
        ),
        || {
            let (mut ctx, dd, w, _primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 32), DD::OK);
            // A video-memory surface made after the mode change (its creation accounts for the
            // change: Wine ddraw_surface_create -> ddraw_update_lost_surfaces) is not lost.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x2 | 0x4); // CAPS | HEIGHT | WIDTH
            ctx.memory.write::<u32>(DESC + 8, 16);
            ctx.memory.write::<u32>(DESC + 12, 16);
            ctx.memory.write::<u32>(DESC + 104, 0x40); // OFFSCREENPLAIN
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let surface = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, surface), DD::OK);
            let states: Rc<RefCell<Vec<(u32, DD, DD)>>> = Rc::default();
            let st = states.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
                    if addr == HOOK {
                        ctx.cpu.regs.esp -= 4;
                        let coop = crate::ddraw::methods::test_cooperative_level(dd);
                        let lost = IDirectDrawSurface::IsLost(ctx, surface);
                        st.borrow_mut().push((a[1], coop, lost));
                    }
                    ctx.cpu.regs.eax = 0;
                }))
            });
            DDrawWindowProc(ctx, w, 0x001c, 0, 0); // WM_ACTIVATEAPP(FALSE)
            let states = states.borrow();
            let first = states.iter().find(|s| s.0 == 0x0046); // WM_WINDOWPOSCHANGING
            assert_eq!(
                first.map(|s| (s.1, s.2)),
                Some((DD::OK, DD::OK)),
                "{states:x?}"
            );
            let display = states.iter().find(|s| s.0 == 0x007e); // WM_DISPLAYCHANGE
            assert_eq!(
                display.map(|s| (s.1, s.2)),
                Some((DD::OK, DD::ERR_SURFACELOST)),
                "{states:x?}"
            );
            assert_eq!(
                crate::ddraw::methods::test_cooperative_level(dd),
                DD::ERR_NOEXCLUSIVEMODE
            );
        },
    );
}

/// ddraw2.c test_lost_device 9393-9406 (ddraw4.c 10777-10786, ddraw7.c 10799-10808; todo_wine
/// there, so Windows): leaving exclusive mode through IDirectDraw2 and later loses the primary
/// and the video-memory surfaces (Flip of the primary: DDERR_SURFACELOST, not
/// DDERR_NOEXCLUSIVEMODE); system-memory surfaces stay. Through IDirectDraw nothing is lost
/// (ddraw1.c 8859-8871, entering_exclusive_mode_loses_the_surfaces above).
#[test]
fn leaving_exclusive_mode_through_ddraw2_loses_the_surfaces() {
    in_own_process(
        concat!(
            module_path!(),
            "::leaving_exclusive_mode_through_ddraw2_loses_the_surfaces"
        ),
        || {
            let (mut ctx, w) = setup("ddraw");
            let ctx = &mut ctx;
            unsafe {
                IDirectDraw2::VTABLE = 0x8104;
            }
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            const IID: u32 = 0x2000;
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw2")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw2");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
            let dd2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            let make = |ctx: &mut Context, flags: u32, caps: u32| {
                ctx.memory[DESC..][..108].fill(0);
                ctx.memory.write::<u32>(DESC, 108);
                ctx.memory.write::<u32>(DESC + 4, flags);
                ctx.memory.write::<[u32; 2]>(DESC + 8, [64, 64]); // height, width
                ctx.memory.write::<u32>(DESC + 20, 1); // dwBackBufferCount
                ctx.memory.write::<u32>(DESC + 104, caps);
                assert_eq!(IDirectDraw2::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
                ctx.memory.read::<u32>(OUT)
            };
            // 9293-9325: a complex flipping primary, a system-memory and a video-memory surface.
            let primary = make(ctx, 0x1 | 0x20, 0x200 | 0x8 | 0x10);
            let sysmem = make(ctx, 0x1 | 0x2 | 0x4, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
            let vidmem = make(ctx, 0x1 | 0x2 | 0x4, 0x40 | 0x4000); // OFFSCREENPLAIN | VIDEOMEMORY
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, vidmem), DD::OK);

            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, w, NORMAL),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST,
                "9397"
            );
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_SURFACELOST,
                "9399"
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, sysmem), DD::OK, "9401");
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, vidmem),
                DD::ERR_SURFACELOST,
                "9405"
            );
        },
    );
}

/// ddraw2.c test_lost_device 9500-9519 (ddraw4.c 10929-10931, ddraw7.c 10953-10955) and
/// test_flip 6062-6066: leaving exclusive mode through IDirectDraw2 for DDSCL_NORMAL |
/// DDSCL_FULLSCREEN keeps the surfaces (IsLost DD_OK, the primary's Flip
/// DDERR_NOEXCLUSIVEMODE), unlike DDSCL_NORMAL alone (issue 1638).
#[test]
fn leaving_exclusive_mode_for_normal_fullscreen_keeps_the_surfaces() {
    in_own_process(
        concat!(
            module_path!(),
            "::leaving_exclusive_mode_for_normal_fullscreen_keeps_the_surfaces"
        ),
        || {
            let (mut ctx, w) = setup("ddraw");
            let ctx = &mut ctx;
            unsafe {
                IDirectDraw2::VTABLE = 0x8104;
            }
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            const IID: u32 = 0x2000;
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw2")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw2");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
            let dd2 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x20);
            ctx.memory.write::<u32>(DESC + 20, 1);
            ctx.memory.write::<u32>(DESC + 104, 0x200 | 0x8 | 0x10);
            assert_eq!(IDirectDraw2::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
            let primary = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, w, NORMAL | 0x1),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK, "9516");
            assert_eq!(
                IDirectDrawSurface::Flip(ctx, primary, 0, 1),
                DD::ERR_NOEXCLUSIVEMODE,
                "9519"
            );
        },
    );
}
