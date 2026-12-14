//! A display mode change the program makes itself (ChangeDisplaySettings) while a DirectDraw
//! object is exclusive: ddraw's window procedure hears the WM_DISPLAYCHANGE before the program,
//! refits the exclusive window to the new mode (WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED)
//! and loses the surfaces (ddraw1.c test_coop_level_mode_set 3264-3279 and its
//! exclusive_messages; ddraw2.c 3346-3361, ddraw4.c 3586-3601, ddraw7.c 3454-3469). Wine:
//! dlls/wined3d/device.c device_process_message (WM_DISPLAYCHANGE ->
//! device_parent->ops->mode_changed) and dlls/ddraw/ddraw.c device_parent_mode_changed.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_coop_level_mode_set

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::tests_lost_lock::{HOOK, TEST_PROC, exclusive_flip_chain};
use super::*;
use crate::test_util::{ON_CALLBACK, OnCallback, in_own_process};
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

const DEVMODE_AT: u32 = 0x2400;

/// The window's procedure is ddraw's (HOOK runs DDrawWindowProc, which calls the program's
/// TEST_PROC), so a broadcast WM_DISPLAYCHANGE goes the way it does on Windows. The program's
/// first WM_DISPLAYCHANGE handler calls ChangeDisplaySettingsA(1024x768). Logs (procedure,
/// message).
fn through_ddraw(log: Rc<RefCell<Vec<(u32, u32)>>>, changed: Rc<Cell<bool>>) -> OnCallback {
    Box::new(move |ctx: &mut Context, addr, a| {
        log.borrow_mut().push((addr, a[1]));
        // Each nested guest callback runs with ON_CALLBACK taken: put a copy back for it.
        ON_CALLBACK.with(|c| *c.borrow_mut() = Some(through_ddraw(log.clone(), changed.clone())));
        let ret = if addr == HOOK {
            DDrawWindowProc(ctx, a[0], a[1], a[2], a[3])
        } else if addr == TEST_PROC && a[1] == WM_DISPLAYCHANGE && !changed.replace(true) {
            ctx.memory[DEVMODE_AT..][..156].fill(0);
            ctx.memory.write::<u16>(DEVMODE_AT + 36, 156); // dmSize
            ctx.memory
                .write::<u32>(DEVMODE_AT + 40, 0x0008_0000 | 0x0010_0000); // PELSWIDTH | PELSHEIGHT
            ctx.memory.write::<[u32; 2]>(DEVMODE_AT + 108, [1024, 768]);
            assert_eq!(crate::user32::ChangeDisplaySettingsA(ctx, DEVMODE_AT, 0), 0);
            0
        } else {
            0
        };
        // HOOK (a five-argument callback) stands for ddraw's procedure, which takes four.
        if addr == HOOK {
            ctx.cpu.regs.esp -= 4;
        }
        ctx.cpu.regs.eax = ret;
    })
}

/// SetDisplayMode refits the exclusive window once, inline, and its own WM_DISPLAYCHANGE
/// doesn't refit it again; a ChangeDisplaySettings the program makes from that
/// WM_DISPLAYCHANGE is its own change, which ddraw's procedure handles (refit to the new mode;
/// Wine: device_parent_mode_changed on every WM_DISPLAYCHANGE, ddraw1.c test_coop_level_mode_set).
#[test]
fn own_broadcast_refits_once_and_a_nested_program_change_is_handled() {
    in_own_process(
        concat!(
            module_path!(),
            "::own_broadcast_refits_once_and_a_nested_program_change_is_handled"
        ),
        || {
            let (mut ctx, dd, w, _primary) = exclusive_flip_chain();
            let ctx = &mut ctx;
            let log: Rc<RefCell<Vec<(u32, u32)>>> = Rc::default();
            let changed: Rc<Cell<bool>> = Rc::default();
            ON_CALLBACK
                .with(|c| *c.borrow_mut() = Some(through_ddraw(log.clone(), changed.clone())));
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 800, 600, 32), DD::OK);
            assert!(changed.get(), "the program heard no WM_DISPLAYCHANGE");
            let got = log.borrow().clone();
            let first = got
                .iter()
                .position(|&m| m == (TEST_PROC, WM_DISPLAYCHANGE))
                .unwrap_or(got.len());
            let refits = |ms: &[(u32, u32)]| ms.iter().filter(|m| **m == (HOOK, 0x46)).count();
            // SetDisplayMode: one refit before the program hears of the mode.
            assert_eq!(refits(&got[..first]), 1, "{got:x?}");
            // The program's ChangeDisplaySettings: ddraw's procedure refits the window again.
            assert_eq!(refits(&got[first..]), 1, "{got:x?}");
            assert_eq!(window_rect(ctx, w), [0, 0, 1024, 768]);
        },
    );
}
