//! SetCooperativeLevel(DDSCL_NORMAL) leaving exclusive mode through IDirectDraw2+ restores the
//! registry's display mode while the object is still exclusive, so the swapchain window (the
//! window this call passes) is refitted to it before WM_DISPLAYCHANGE: WM_WINDOWPOSCHANGING,
//! WM_WINDOWPOSCHANGED (whose DefWindowProc sends WM_SIZE, seeing the registry's mode), then
//! WM_DISPLAYCHANGE (ddraw2.c test_coop_level_mode_set 3877-3897 and, with another window,
//! 3960-3982: "messages are sent to the new window"; ddraw7.c 3981-3999, 4066-4086). Issue 2411.
//! Wine: dlls/ddraw/ddraw.c ddraw_set_cooperative_level (ddraw_create_swapchain, then
//! ddraw7_RestoreDisplayMode before cooperative_level is stored) and device_parent_mode_changed.
// provenance: wine-informed dlls/ddraw/tests/ddraw2.c test_coop_level_mode_set

use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, ON_CALLBACK, in_own_process},
    user32::{CreateWindowExA, HWND},
};
use runtime::Context;

const OUT: u32 = 0x2010;
const IID: u32 = 0x2000;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const TEST_PROC: u32 = CALLBACK_4;
const HOOK: u32 = CALLBACK_A;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_DISPLAYCHANGE: u32 = 0x7e;

/// (window, message, the display mode as it arrives) of every message either procedure gets.
type Log = Rc<RefCell<Vec<(u32, u32, (u32, u32, u32))>>>;

fn log_messages() -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            // HOOK (a five-argument callback) stands for ddraw's procedure, which takes four.
            if addr == HOOK {
                ctx.cpu.regs.esp -= 4;
            }
            if addr == HOOK || addr == TEST_PROC {
                l.borrow_mut()
                    .push((a[0], a[1], crate::user32::display_mode()));
            }
            ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
        }))
    });
    log
}

/// A second window of the test window's class (tests_lost_device::setup's).
fn second_window(ctx: &mut Context) -> u32 {
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(0x1_0400),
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
    hwnd.to_raw()
}

/// The object through `iid` ("IID_IDirectDraw2", or None for IDirectDraw), exclusive on `w`
/// in a mode other than the registry's; the log starts after that.
fn exclusive_in_other_mode(ctx: &mut Context, w: u32, iid: Option<&str>) -> (u32, Log) {
    unsafe {
        IDirectDraw2::VTABLE = 0x8104;
    }
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let mut dd = ctx.memory.read::<u32>(OUT);
    if let Some(iid) = iid {
        let g = crate::iids::KNOWN
            .iter()
            .find(|(n, _, _)| *n == iid)
            .map(|(_, g, _)| *g)
            .expect("iid");
        crate::guest::write_bytes(&mut ctx.memory, IID, &g);
        assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
        dd = ctx.memory.read::<u32>(OUT);
    }
    let registry = crate::user32::registry_mode();
    let (mw, mh) = if (registry.0, registry.1) == (640, 480) {
        (800, 600)
    } else {
        (640, 480)
    };
    // IDirectDraw2's methods take the IDirectDraw ones' places in this vtable-free test.
    assert_eq!(
        IDirectDraw2::SetCooperativeLevel(ctx, dd, w, EXCLUSIVE_FULLSCREEN),
        DD::OK
    );
    assert_eq!(
        IDirectDraw2::SetDisplayMode(ctx, dd, mw, mh, 32, 0, 0),
        DD::OK
    );
    assert_eq!(crate::user32::display_mode(), (mw, mh, 32));
    (dd, log_messages())
}

fn of(log: &Log, w: u32) -> Vec<(u32, (u32, u32, u32))> {
    log.borrow()
        .iter()
        .filter(|m| m.0 == w)
        .map(|m| (m.1, m.2))
        .collect()
}

/// ddraw2.c 3877-3897: the window is refitted, with the mode already the registry's, before
/// WM_DISPLAYCHANGE (3891: exclusive_messages all received; 3893: WM_SIZE's screen size).
#[test]
fn normal_refits_the_window_to_the_restored_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::normal_refits_the_window_to_the_restored_mode"
        ),
        || {
            let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
            let ctx = &mut ctx;
            let (dd, log) = exclusive_in_other_mode(ctx, w, Some("IID_IDirectDraw2"));
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd, w, NORMAL),
                DD::OK
            );
            let registry = crate::user32::registry_mode();
            assert_eq!(crate::user32::display_mode(), registry);
            let got = of(&log, w);
            let want = [WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED, WM_DISPLAYCHANGE];
            let seq: Vec<u32> = got
                .iter()
                .map(|m| m.0)
                .filter(|m| want.contains(m))
                .collect();
            // The NOTOPMOST SetWindowPos may add a WM_WINDOWPOSCHANGING/CHANGED pair first; the
            // refit's pair comes before the WM_DISPLAYCHANGE.
            assert!(seq.ends_with(&want), "{got:x?}");
            let changed = got
                .iter()
                .rev()
                .find(|m| m.0 == WM_WINDOWPOSCHANGED)
                .expect("WM_WINDOWPOSCHANGED");
            assert_eq!(changed.1, registry, "the refit sees the registry mode");
            let rect = crate::user32::get_rect(HWND::from_raw(w)).expect("rect");
            assert_eq!(
                (rect.right - rect.left, rect.bottom - rect.top),
                (registry.0 as i32, registry.1 as i32),
                "the window covers the registry mode"
            );
        },
    );
}

/// ddraw2.c 3960-3982: SetCooperativeLevel(window2, DDSCL_NORMAL) refits window2 (the new
/// swapchain window); the old exclusive window gets no WM_SIZE (3977: screen_size stays 0).
#[test]
fn normal_on_another_window_refits_that_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::normal_on_another_window_refits_that_window"
        ),
        || {
            let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
            let ctx = &mut ctx;
            let w2 = second_window(ctx);
            let (dd, log) = exclusive_in_other_mode(ctx, w, Some("IID_IDirectDraw2"));
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd, w2, NORMAL),
                DD::OK
            );
            let registry = crate::user32::registry_mode();
            let got2 = of(&log, w2);
            let changed = got2
                .iter()
                .find(|m| m.0 == WM_WINDOWPOSCHANGED)
                .unwrap_or_else(|| panic!("window2 not refitted: {got2:x?}"));
            assert_eq!(changed.1, registry);
            let got = of(&log, w);
            // The old window hears of the mode (WM_DISPLAYCHANGE) but isn't resized.
            assert!(
                !got.iter()
                    .any(|m| m.0 == WM_WINDOWPOSCHANGED && m.1 == registry),
                "{got:x?}"
            );
        },
    );
}

/// SetCooperativeLevel(NULL, DDSCL_NORMAL): the mode comes back but no window is refitted (Wine:
/// device_parent_mode_changed, no swapchain window: "Nothing to resize").
#[test]
fn normal_without_a_window_refits_nothing() {
    in_own_process(
        concat!(module_path!(), "::normal_without_a_window_refits_nothing"),
        || {
            let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
            let ctx = &mut ctx;
            let (dd, log) = exclusive_in_other_mode(ctx, w, Some("IID_IDirectDraw2"));
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd, 0, NORMAL),
                DD::OK
            );
            assert_eq!(
                crate::user32::display_mode(),
                crate::user32::registry_mode()
            );
            let got = of(&log, w);
            assert!(!got.iter().any(|m| m.0 == WM_WINDOWPOSCHANGED), "{got:x?}");
            assert!(got.iter().any(|m| m.0 == WM_DISPLAYCHANGE), "{got:x?}");
        },
    );
}

/// Through IDirectDraw the mode stays (Wine: ddraw1_SetCooperativeLevel passes
/// restore_mode_on_normal FALSE), so nothing is refitted.
#[test]
fn ddraw1_normal_keeps_the_mode() {
    in_own_process(
        concat!(module_path!(), "::ddraw1_normal_keeps_the_mode"),
        || {
            let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
            let ctx = &mut ctx;
            let (dd, log) = exclusive_in_other_mode(ctx, w, None);
            let mode = crate::user32::display_mode();
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, w, NORMAL), DD::OK);
            assert_eq!(crate::user32::display_mode(), mode);
            let got = of(&log, w);
            assert!(!got.iter().any(|m| m.0 == WM_DISPLAYCHANGE), "{got:x?}");
        },
    );
}
