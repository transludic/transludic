//! A display mode change the program makes itself (ChangeDisplaySettings) while a DirectDraw
//! object is exclusive: ddraw's window procedure hears the WM_DISPLAYCHANGE before the program,
//! refits the exclusive window to the new mode (WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED)
//! and loses the surfaces (ddraw1.c test_coop_level_mode_set 3264-3279 and its
//! exclusive_messages; ddraw2.c 3346-3361, ddraw4.c 3586-3601, ddraw7.c 3454-3469). Wine:
//! dlls/wined3d/device.c device_process_message (WM_DISPLAYCHANGE ->
//! device_parent->ops->mode_changed) and dlls/ddraw/ddraw.c device_parent_mode_changed.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_coop_level_mode_set

use std::{cell::RefCell, rc::Rc};

use super::tests_lost_lock::{HOOK, TEST_PROC, exclusive_flip_chain};
use super::*;
use crate::test_util::{ON_CALLBACK, in_own_process};
use runtime::Context;

const WM_DISPLAYCHANGE: u32 = 0x7e;
const RECT_AT: u32 = 0x2300;

fn window_rect(ctx: &mut Context, w: u32) -> [i32; 4] {
    let hwnd = crate::user32::HWND::from_raw(w);
    assert!(crate::user32::GetWindowRect(
        ctx,
        hwnd,
        crate::Ptr::new(RECT_AT)
    ));
    ctx.memory.read::<[i32; 4]>(RECT_AT)
}

/// Logs (procedure, message) of every message the window's procedure (ddraw's, HOOK) and the
/// program's (TEST_PROC) receive.
fn log_messages() -> Rc<RefCell<Vec<(u32, u32)>>> {
    let log: Rc<RefCell<Vec<(u32, u32)>>> = Rc::default();
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            if addr == HOOK {
                ctx.cpu.regs.esp -= 4;
            }
            l.borrow_mut().push((addr, a[1]));
            ctx.cpu.regs.eax = 0;
        }))
    });
    log
}

#[test]
fn programs_mode_change_refits_the_exclusive_window_and_loses_the_surfaces() {
    in_own_process(
        concat!(
            module_path!(),
            "::programs_mode_change_refits_the_exclusive_window_and_loses_the_surfaces"
        ),
        || {
            let (mut ctx, _dd, w, primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            assert_eq!(IDirectDrawSurface::IsLost(ctx, primary), DD::OK);
            assert!(crate::user32::set_mode(Some((800, 600, 32))));
            let log = log_messages();
            DDrawWindowProc(ctx, w, WM_DISPLAYCHANGE, 32, 600 << 16 | 800);
            let got: Vec<u32> = log.borrow().iter().map(|m| m.1).collect();
            // exclusive_messages: WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, then the program's
            // WM_DISPLAYCHANGE (Wine's WM_SIZE comes from DefWindowProc's WM_WINDOWPOSCHANGED,
            // which the test's procedure doesn't call).
            let want = [0x46, 0x47, WM_DISPLAYCHANGE];
            let seq: Vec<u32> = got.iter().copied().filter(|m| want.contains(m)).collect();
            assert_eq!(seq, want, "{got:x?}");
            assert_eq!(log.borrow().last(), Some(&(TEST_PROC, WM_DISPLAYCHANGE)));
            // ddraw1.c:3270, 3279.
            assert_eq!(
                IDirectDrawSurface::IsLost(ctx, primary),
                DD::ERR_SURFACELOST
            );
            assert_eq!(window_rect(ctx, w), [0, 0, 800, 600]);
        },
    );
}
