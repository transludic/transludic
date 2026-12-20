//! Lock of a lost surface (ddraw1.c test_coop_level_d3d_state 1329-1343, ddraw7.c
//! test_lost_device): DDERR_SURFACELOST, with the description's lpSurface left as it was, until
//! Restore. Wine: dlls/ddraw/surface.c ddraw_surface{7,4}_Lock and ddraw_surface_lock_ddsd check
//! ddraw_surface_is_lost after surface_validate_lock_desc and before surface_lock (which is
//! what zeroes lpSurface). Issue 1622.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_coop_level_d3d_state

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, ON_CALLBACK, context_of, in_own_process},
    user32::{CreateWindowExA, HWND, RegisterClassExA},
};
use runtime::Context;

const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
pub(super) const TEST_PROC: u32 = CALLBACK_4;
pub(super) const HOOK: u32 = CALLBACK_A;

/// An exclusive DirectDraw object on a test window with a primary flip chain of one back
/// buffer, in guest memory and a heap large enough to lock a 32-bit 640x480 primary.
pub(super) fn exclusive_flip_chain() -> (Context, u32, u32, u32) {
    let mut ctx = context_of(0x100_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0xc0_0000);
    crate::kernel32::register_export("ddraw", focus_window::EXPORT, HOOK);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
    }
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            // HOOK (a five-argument callback) stands for ddraw's procedure, which takes four.
            if addr == HOOK {
                ctx.cpu.regs.esp -= 4;
            }
            ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
        }))
    });
    let name = 0x1_0400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"ddraw_lost_lock_wc\0");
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
    let w = hwnd.to_raw();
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

fn lock(ctx: &mut Context, surface: u32) -> (DD, u32) {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    ctx.memory.write::<u32>(DESC + 36, 0xdead_beef); // lpSurface
    let hr = IDirectDrawSurface::Lock(ctx, surface, 0, DESC, 0x10, 0); // DDLOCK_READONLY
    (hr, ctx.memory.read::<u32>(DESC + 36))
}

#[test]
fn a_lost_surface_does_not_lock_until_restored() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_lost_surface_does_not_lock_until_restored"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            // Leaving and entering exclusive mode again loses the surfaces (ddraw1.c:1329).
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, w, NORMAL), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            // ddraw1.c:1334-1335: refused before the description is touched.
            assert_eq!(lock(ctx, primary), (DD::ERR_SURFACELOST, 0xdead_beef));
            // A bad dwSize is still DDERR_INVALIDPARAMS first (surface_validate_lock_desc).
            ctx.memory.write::<u32>(DESC, 0);
            assert_eq!(
                IDirectDrawSurface::Lock(ctx, primary, 0, DESC, 0x10, 0),
                DD::ERR_INVALIDPARAMS
            );
            // ddraw1.c:1337-1343: restored, it locks (and nothing was left locked).
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::OK);
            let (hr, bits) = lock(ctx, primary);
            assert_eq!(hr, DD::OK);
            assert_ne!(bits, 0xdead_beef);
            assert_ne!(bits, 0);
            assert_eq!(IDirectDrawSurface::Unlock(ctx, primary, 0), DD::OK);
        },
    );
}

/// Wine: dlls/ddraw/ddraw.c ddraw_update_lost_surfaces' workaround (5063-5075): a device lost
/// by a deactivation (DDRAW_DEVICE_STATE_LOST) whose focus window is the foreground one again
/// is NOT_RESTORED, so a Restore made before WM_ACTIVATEAPP(TRUE) arrives succeeds and the
/// surface locks again. Wine's motivating game is Railroad Tycoon 2 (restores from
/// WM_QUERYNEWPALETTE); rct2demo is on our list. Without it the surfaces stay lost and every
/// Lock is DDERR_SURFACELOST (issue 1622).
#[test]
fn restore_in_the_foreground_before_activation() {
    in_own_process(
        concat!(
            module_path!(),
            "::restore_in_the_foreground_before_activation"
        ),
        || {
            let (mut ctx, dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            const WM_ACTIVATEAPP: u32 = 0x1c;
            DDrawWindowProc(ctx, w, WM_ACTIVATEAPP, 0, 0);
            assert_eq!(methods::test_cooperative_level(dd), DD::ERR_NOEXCLUSIVEMODE);
            // Another window (the desktop) in the foreground: still lost.
            let desktop = HWND::from_raw(crate::user32::DESKTOP_HWND);
            assert!(crate::user32::SetForegroundWindow(ctx, desktop));
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::ERR_WRONGMODE);
            // The focus window is the foreground one again, before its WM_ACTIVATEAPP(TRUE).
            assert!(crate::user32::SetForegroundWindow(ctx, HWND::from_raw(w)));
            assert_eq!(crate::user32::GetForegroundWindow(ctx).to_raw(), w);
            assert_eq!(IDirectDrawSurface::Restore(ctx, primary), DD::OK);
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert_eq!(methods::test_cooperative_level(dd), DD::OK);
            let (hr, _) = lock(ctx, primary);
            assert_eq!(hr, DD::OK);
            assert_eq!(IDirectDrawSurface::Unlock(ctx, primary, 0), DD::OK);
        },
    );
}
