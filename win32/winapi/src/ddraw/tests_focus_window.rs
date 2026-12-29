//! DDSCL_EXCLUSIVE subclasses the window with ddraw's procedure (issue 1227). Expected values from
//! Wine's dlls/ddraw/tests/ddraw1.c test_wndproc (and its ddraw2/4/7 twins): the procedure is
//! ddraw's while exclusive, the program's again after DDSCL_NORMAL or the last Release, and only
//! if the window's procedure is still ddraw's then; once the program replaced it, a later
//! DDSCL_EXCLUSIVE doesn't subclass the window again until ddraw lets it go.

use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, CALLBACK_B, ON_CALLBACK, context_of, in_own_process},
    user32::{CreateWindowExA, GetWindowLongA, HWND, RegisterClassExA, SetWindowLongA},
};
use runtime::Context;

const OUT: u32 = 0x2010;
const GWL_WNDPROC: i32 = -4;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const NORMAL_FULLSCREEN: u32 = 0x8 | 0x1;
/// The program's procedure (Wine's test_proc), ddraw's (the DDrawWindowProc builtin's address
/// here: never called through it, as CALLBACK_A takes 5 arguments) and another the program sets
/// (Wine's DefWindowProcA; not 0, which SetWindowLong takes as the class's procedure).
const TEST_PROC: u32 = CALLBACK_4;
const HOOK: u32 = CALLBACK_A;
const OTHER: u32 = CALLBACK_B;

type Log = Rc<RefCell<Vec<(u32, u32, u32)>>>;

/// A context with a heap and the vtables, "DDrawWindowProc" at HOOK, and a table window
/// (RegisterClassExA) whose procedure TEST_PROC logs (procedure, hwnd, msg).
fn setup(dll: &str) -> (Context, u32, Log) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::register_export(dll, focus_window::EXPORT, HOOK);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
    }
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            // HOOK (a five-argument callback, as OTHER is) stands for ddraw's procedure, which takes four:
            // messages user32 sends the subclassed window (SetCooperativeLevel's activation)
            // must not pop a fifth. Only the program's procedure is logged.
            if addr == HOOK || addr == OTHER {
                ctx.cpu.regs.esp -= 4;
            } else {
                l.borrow_mut().push((addr, a[0], a[1]));
            }
            ctx.cpu.regs.eax = u32::from(matches!(a[1], 0x81 | 0x13)); // WM_NCCREATE, WM_QUERYOPEN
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
    (ctx, hwnd.to_raw(), log)
}

fn proc_of(ctx: &mut Context, hwnd: u32) -> u32 {
    GetWindowLongA(ctx, HWND::from_raw(hwnd), GWL_WNDPROC)
}

fn set_proc(ctx: &mut Context, hwnd: u32, p: u32) -> u32 {
    SetWindowLongA(ctx, HWND::from_raw(hwnd), GWL_WNDPROC, p)
}

fn create(ctx: &mut Context) -> u32 {
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn exclusive_mode_subclasses_the_window_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_mode_subclasses_the_window_as_wine"
        ),
        || {
            let (mut ctx, w, _log) = setup("ddraw");
            let ctx = &mut ctx;
            let scl = |ctx: &mut Context, dd: u32, flags: u32| {
                assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, w, flags), DD::OK);
            };

            // DDSCL_EXCLUSIVE replaces the procedure; the last Release puts it back.
            let dd = create(ctx);
            assert_eq!(proc_of(ctx, w), TEST_PROC);
            scl(ctx, dd, EXCLUSIVE_FULLSCREEN);
            assert_eq!(proc_of(ctx, w), HOOK); // ddraw1.c:2600
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(proc_of(ctx, w), TEST_PROC);

            // DDSCL_NORMAL doesn't.
            let dd = create(ctx);
            scl(ctx, dd, NORMAL_FULLSCREEN);
            assert_eq!(proc_of(ctx, w), TEST_PROC);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(proc_of(ctx, w), TEST_PROC);

            // Restored only while the procedure is still ddraw's.
            let dd = create(ctx);
            scl(ctx, dd, EXCLUSIVE_FULLSCREEN);
            assert_eq!(proc_of(ctx, w), HOOK); // ddraw1.c:2634
            scl(ctx, dd, NORMAL);
            assert_eq!(proc_of(ctx, w), TEST_PROC);
            scl(ctx, dd, EXCLUSIVE_FULLSCREEN);
            assert_eq!(set_proc(ctx, w, OTHER), HOOK); // ddraw1.c:2645
            scl(ctx, dd, NORMAL);
            assert_eq!(proc_of(ctx, w), OTHER);
            // ddraw still has the window: no second subclassing.
            scl(ctx, dd, EXCLUSIVE_FULLSCREEN);
            assert_eq!(set_proc(ctx, w, HOOK), OTHER);
            // ddraw's procedure is back in place: the Release restores the program's.
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(proc_of(ctx, w), TEST_PROC);

            let dd = create(ctx);
            scl(ctx, dd, EXCLUSIVE_FULLSCREEN);
            assert_eq!(set_proc(ctx, w, OTHER), HOOK); // ddraw1.c:2670
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(proc_of(ctx, w), OTHER);
        },
    );
}

/// ddraw's procedure passes messages on to the program's, and WM_DESTROY lets the window go
/// (Wine: wined3d_wndproc -> device_process_message -> wined3d_unregister_window, then
/// CallWindowProc of the saved procedure).
#[test]
fn window_proc_forwards_and_lets_go_on_destroy() {
    in_own_process(
        concat!(
            module_path!(),
            "::window_proc_forwards_and_lets_go_on_destroy"
        ),
        || {
            let (mut ctx, w, log) = setup("ddraw");
            let ctx = &mut ctx;
            let dd = create(ctx);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(proc_of(ctx, w), HOOK);
            log.borrow_mut().clear();
            DDrawWindowProc(ctx, w, 0x0400, 1, 2); // WM_USER
            DDrawWindowProc(ctx, w, 0x001c, 1, 0); // WM_ACTIVATEAPP
            // (The activation's refit sends the window HOOK's messages, not logged.)
            assert_eq!(
                *log.borrow(),
                [(TEST_PROC, w, 0x0400), (TEST_PROC, w, 0x001c)]
            );
            log.borrow_mut().clear();
            DDrawWindowProc(ctx, w, 0x0002, 0, 0); // WM_DESTROY
            assert_eq!(*log.borrow(), [(TEST_PROC, w, 0x0002)]);
            assert_eq!(proc_of(ctx, w), TEST_PROC);
            // The window is no longer ddraw's: Release leaves its procedure alone.
            assert_eq!(set_proc(ctx, w, OTHER), TEST_PROC);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(proc_of(ctx, w), OTHER);
        },
    );
}

/// The exclusive window's WM_ACTIVATEAPP (issue 1239; Wine: wined3d_swapchain_activate, expected
/// values from tests/ddraw1.c test_coop_level_mode_set 3283-3305): losing activation puts the
/// registry's mode back and minimizes the window; regaining it applies ddraw's mode again (the
/// one SetCooperativeLevel or the exclusive primary last saw), not the mode current at the loss.
#[test]
fn activate_app_restores_and_reapplies_the_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::activate_app_restores_and_reapplies_the_mode"
        ),
        || {
            let (mut ctx, w, _log) = setup("ddraw");
            let ctx = &mut ctx;
            let registry = crate::user32::registry_mode();
            let ddraw_mode = (800, 600, 32);
            assert_ne!(registry, ddraw_mode);
            let dd = create(ctx);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 800, 600, 32), DD::OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            // Exclusive mode activated the window (ddrawmodes.c:708, issue 1385).
            assert_eq!(crate::user32::GetForegroundWindow(ctx).to_raw(), w);
            // Another mode is current when activation goes (ChangeDisplaySettings, 3267).
            crate::user32::set_mode(Some((1024, 768, 32)));

            DDrawWindowProc(ctx, w, 0x001c, 0, 0); // WM_ACTIVATEAPP(FALSE)
            assert_eq!(crate::user32::display_mode(), registry); // ddraw1.c:3290
            assert!(crate::user32::IsIconic(ctx, HWND::from_raw(w)));

            DDrawWindowProc(ctx, w, 0x001c, 1, 0); // WM_ACTIVATEAPP(TRUE)
            assert_eq!(crate::user32::display_mode(), ddraw_mode); // ddraw1.c:3305
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
            assert_eq!(crate::user32::display_mode(), registry);
        },
    );
}

/// An exclusive DirectDraw at 800x600x32 on the test window, the window activated (issue 1385).
fn exclusive_at_800() -> (Context, u32, u32) {
    let (mut ctx, w, _log) = setup("ddraw");
    let dd = create(&mut ctx);
    assert_eq!(
        IDirectDraw::SetDisplayMode(&mut ctx, dd, 800, 600, 32),
        DD::OK
    );
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(&mut ctx, dd, w, EXCLUSIVE_FULLSCREEN),
        DD::OK
    );
    assert_eq!(crate::user32::GetForegroundWindow(&mut ctx).to_raw(), w);
    (ctx, dd, w)
}

/// The web host's Activate posts WM_ACTIVATEAPP(TRUE) on every focus return, with no
/// WM_ACTIVATEAPP(FALSE) before it (round-1 review (a)). On Windows the exclusive program's
/// activation follows a loss of it (Wine: device_parent_activate moves DDRAW_DEVICE_STATE_LOST
/// to NOT_RESTORED only), so an activation with no deactivation before it neither sets ddraw's
/// mode again nor refits the window.
#[test]
fn activate_app_without_deactivation_changes_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::activate_app_without_deactivation_changes_nothing"
        ),
        || {
            let (mut ctx, dd, w) = exclusive_at_800();
            let ctx = &mut ctx;
            let other = (1024, 768, 32);
            crate::user32::set_mode(Some(other));
            DDrawWindowProc(ctx, w, 0x001c, 1, 0); // WM_ACTIVATEAPP(TRUE), no FALSE before
            assert_eq!(crate::user32::display_mode(), other);
            // A real loss and return still apply ddraw's mode (ddraw1.c:3305).
            DDrawWindowProc(ctx, w, 0x001c, 0, 0);
            DDrawWindowProc(ctx, w, 0x001c, 1, 0);
            assert_eq!(crate::user32::display_mode(), (800, 600, 32));
            // A second activation is the host's again: nothing.
            crate::user32::set_mode(Some(other));
            DDrawWindowProc(ctx, w, 0x001c, 1, 0);
            assert_eq!(crate::user32::display_mode(), other);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
        },
    );
}

/// Deactivation minimizes the exclusive window (ShowWindow(SW_MINIMIZE)); on Windows the user
/// restores it from the taskbar, which the web host doesn't have: its activation restores it
/// (round-1 review (b); Wine's test does ShowWindow(SW_RESTORE), ddraw1.c:3293).
#[test]
fn activate_app_restores_a_minimized_window() {
    in_own_process(
        concat!(module_path!(), "::activate_app_restores_a_minimized_window"),
        || {
            let (mut ctx, dd, w) = exclusive_at_800();
            let ctx = &mut ctx;
            DDrawWindowProc(ctx, w, 0x001c, 0, 0);
            assert!(crate::user32::IsIconic(ctx, HWND::from_raw(w)));
            DDrawWindowProc(ctx, w, 0x001c, 1, 0);
            assert!(!crate::user32::IsIconic(ctx, HWND::from_raw(w)));
            assert!(crate::user32::IsWindowVisible(ctx, HWND::from_raw(w)));
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
        },
    );
}

/// TestCooperativeLevel while the device is lost after a deactivation (round-1 review (c); Wine:
/// dlls/ddraw/ddraw.c ddraw7_TestCooperativeLevel, DDERR_NOEXCLUSIVEMODE while device_state is
/// DDRAW_DEVICE_STATE_LOST, which device_parent_activate(FALSE) sets and (TRUE) clears, as does
/// an exclusive SetCooperativeLevel, ddraw_set_cooperative_level).
#[test]
fn test_cooperative_level_is_noexclusivemode_while_lost() {
    in_own_process(
        concat!(
            module_path!(),
            "::test_cooperative_level_is_noexclusivemode_while_lost"
        ),
        || {
            let (mut ctx, dd, w) = exclusive_at_800();
            let ctx = &mut ctx;
            assert_eq!(methods::test_cooperative_level(dd), DD::OK);
            DDrawWindowProc(ctx, w, 0x001c, 0, 0);
            assert_eq!(methods::test_cooperative_level(dd), DD::ERR_NOEXCLUSIVEMODE);
            DDrawWindowProc(ctx, w, 0x001c, 1, 0);
            assert_eq!(methods::test_cooperative_level(dd), DD::OK);

            DDrawWindowProc(ctx, w, 0x001c, 0, 0);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );
            assert_eq!(methods::test_cooperative_level(dd), DD::OK);
            assert_eq!(IDirectDraw::Release(ctx, dd), 0);
        },
    );
}
