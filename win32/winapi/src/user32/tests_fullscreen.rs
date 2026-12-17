//! The display mode's window messages (ddmode): SetWindowPos with its messages
//! (user32::fullscreen), DefWindowProc's WM_WINDOWPOSCHANGED, WM_DISPLAYCHANGE after a mode
//! change, and the style bits DirectDraw's fullscreen setup reads. Expected values from Wine's
//! dlls/ddraw/tests/ddraw7.c (test_coop_level_mode_set's exclusive_messages: WM_WINDOWPOSCHANGING,
//! WM_WINDOWPOSCHANGED, WM_SIZE, WM_DISPLAYCHANGE; test_window_style's WS_VISIBLE and
//! WS_EX_TOPMOST) and dlls/win32u/defwnd.c handle_window_pos_changed.

use std::{cell::RefCell, rc::Rc};

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WM_SIZE: u32 = 0x0005;
const WM_WINDOWPOSCHANGING: u32 = 0x0046;
const WM_WINDOWPOSCHANGED: u32 = 0x0047;
const WM_DISPLAYCHANGE: u32 = 0x007e;
const WM_NCCREATE: u32 = 0x0081;

type Log = Rc<RefCell<Vec<[u32; 4]>>>;

/// A context with a heap, and a window procedure (CALLBACK_4) logging (hwnd, msg, w, l).
fn setup() -> (runtime::Context, Log) {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
            l.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    (ctx, log)
}

/// A top-level table window of `w`x`h` (RegisterClassExA, so it is in the window table).
fn window(ctx: &mut runtime::Context, style: u32, w: u32, h: u32) -> u32 {
    let name = 0x1_0400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"ddmode\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(0x1_0900, wcx);
    let _ = RegisterClassExA(ctx, 0x1_0900);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        0,
        0,
        FromABIParam::from_abi(w),
        FromABIParam::from_abi(h),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd.to_raw()
}

fn msgs(log: &Log, hwnd: u32) -> Vec<u32> {
    log.borrow()
        .iter()
        .filter(|m| m[0] == hwnd)
        .map(|m| m[1])
        .collect()
}

/// set_window_pos_notified: WM_WINDOWPOSCHANGING then WM_WINDOWPOSCHANGED (whose WINDOWPOS has
/// the new rect and SWP_NOCLIENTMOVE, the position being the same), the window moved between.
#[test]
fn set_window_pos_sends_changing_and_changed() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_window_pos_sends_changing_and_changed"
        ),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let hwnd = window(ctx, 0x00cf_0000, 100, 100); // WS_OVERLAPPEDWINDOW
            log.borrow_mut().clear();
            assert!(fullscreen::set_window_pos_notified(
                ctx,
                hwnd,
                0,
                0,
                0,
                640,
                480,
                fullscreen::SWP_NOZORDER | fullscreen::SWP_NOACTIVATE
            ));
            assert_eq!(
                msgs(&log, hwnd),
                [WM_WINDOWPOSCHANGING, WM_WINDOWPOSCHANGED]
            );
            let changed = log.borrow()[1][3];
            let wp = ctx.memory.read::<[u32; 7]>(changed);
            assert_eq!(wp[..6], [hwnd, 0, 0, 0, 640, 480]);
            assert_ne!(wp[6] & 0x1000, 0, "SWP_NOCLIENTMOVE: the position stayed");
            assert_eq!(wp[6] & 0x0800, 0, "the size changed: no SWP_NOCLIENTSIZE");
            assert_eq!(
                get_rect(HWND::from_raw(hwnd)),
                Some(crate::RECT::from_size(640, 480))
            );
            // DefWindowProc's WM_WINDOWPOSCHANGED: WM_SIZE (SIZE_RESTORED, the client size: 640x480
            // less WS_OVERLAPPEDWINDOW's frame, 4 each side and a 19 caption: 632x453); no WM_MOVE
            // (issue 1337; Wine: dlls/win32u/defwnd.c handle_window_pos_changed).
            log.borrow_mut().clear();
            assert_eq!(
                DefWindowProcA(
                    ctx,
                    HWND::from_raw(hwnd),
                    Err(WM_WINDOWPOSCHANGED),
                    0,
                    changed
                ),
                0
            );
            assert_eq!(*log.borrow(), [[hwnd, WM_SIZE, 0, (453 << 16) | 632]]);
        },
    );
}

/// A display mode change sends WM_DISPLAYCHANGE (bits per pixel, MAKELPARAM(width, height)) to
/// the top-level windows; asking for the mode already current sends nothing.
#[test]
fn mode_change_sends_display_change() {
    in_own_process(
        concat!(module_path!(), "::mode_change_sends_display_change"),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let hwnd = window(ctx, 0x00cf_0000, 100, 100);
            log.borrow_mut().clear();
            assert!(set_mode(Some((800, 600, 16))));
            broadcast_display_change(ctx);
            assert_eq!(
                *log.borrow(),
                [[hwnd, WM_DISPLAYCHANGE, 16, (600 << 16) | 800]]
            );
            assert_eq!(GetSystemMetrics(ctx, 0), 800); // SM_CXSCREEN: the mode's
            assert_eq!(GetSystemMetrics(ctx, 1), 600);
            assert!(!set_mode(Some((800, 600, 16))), "the same mode: no change");
            assert!(set_mode(None));
            assert_eq!(display_mode(), registry_mode());
        },
    );
}

/// GWL_STYLE carries WS_VISIBLE while the window is shown, and SetWindowPos's HWND_TOPMOST and
/// HWND_NOTOPMOST set and clear WS_EX_TOPMOST (Wine's ddraw7.c test_window_style reads both).
#[test]
fn style_bits_follow_visibility_and_topmost() {
    in_own_process(
        concat!(module_path!(), "::style_bits_follow_visibility_and_topmost"),
        || {
            let (mut ctx, _log) = setup();
            let ctx = &mut ctx;
            let hwnd = window(ctx, 0x00cf_0000, 100, 100);
            let h = HWND::from_raw(hwnd);
            // (WS_CLIPSIBLINGS: CreateWindowEx gives it to a top-level window, issue 1448.)
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x04cf_0000);
            ShowWindow(ctx, h, 5); // SW_SHOW
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x14cf_0000);
            ShowWindow(ctx, h, 0); // SW_HIDE
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x04cf_0000);
            assert!(SetWindowPos(ctx, h, 0xffff_ffff, 0, 0, 0, 0, 0x3));
            assert_eq!(GetWindowLongA(ctx, h, -20), 0x108); // WS_EX_TOPMOST | WS_EX_WINDOWEDGE (issue 1448)
            assert!(SetWindowPos(ctx, h, 0xffff_fffe, 0, 0, 0, 0, 0x3));
            assert_eq!(GetWindowLongA(ctx, h, -20), 0x100);
            // SWP_SHOWWINDOW / SWP_HIDEWINDOW (ddraw7.c test_window_style hides it this way).
            assert!(SetWindowPos(ctx, h, 0, 0, 0, 0, 0, 0x3 | 0x4 | 0x40));
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x14cf_0000);
            assert!(SetWindowPos(ctx, h, 0xffff_fffe, 0, 0, 0, 0, 0x3 | 0x80));
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x04cf_0000);
        },
    );
}

/// SetWindowLong(GWL_STYLE) sets the shown state with the style's WS_VISIBLE and returns the old
/// style with it (Wine: dlls/win32u/window.c set_window_long replaces the style, WS_VISIBLE
/// included; is_window_visible reads WS_VISIBLE).
#[test]
fn set_style_sets_visibility() {
    in_own_process(
        concat!(module_path!(), "::set_style_sets_visibility"),
        || {
            let (mut ctx, _log) = setup();
            let ctx = &mut ctx;
            let hwnd = window(ctx, 0x00cf_0000, 100, 100);
            let h = HWND::from_raw(hwnd);
            ShowWindow(ctx, h, 5); // SW_SHOW
            assert_eq!(SetWindowLongA(ctx, h, -16, 0x00cf_0000), 0x14cf_0000);
            assert!(!IsWindowVisible(ctx, h));
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x04cf_0000);
            assert_eq!(SetWindowLongA(ctx, h, -16, 0x10cf_0000), 0x04cf_0000);
            assert!(IsWindowVisible(ctx, h));
            assert_eq!(GetWindowLongA(ctx, h, -16), 0x14cf_0000);
        },
    );
}

/// Policy (no Wine counterpart: the host window is ours): a window hidden only by its style
/// (SetWindowLong(GWL_STYLE, WS_POPUP), a fullscreen program's restyle) keeps the host window when
/// another top-level window is shown; one hidden by ShowWindow hands it over.
#[test]
fn style_hide_keeps_the_host_window() {
    in_own_process(
        concat!(module_path!(), "::style_hide_keeps_the_host_window"),
        || {
            let (mut ctx, _log) = setup();
            let ctx = &mut ctx;
            let host = |_: &mut runtime::Context| {
                state()
                    .window
                    .borrow()
                    .as_ref()
                    .map(|w| w.borrow().hwnd.to_raw())
            };
            let a = window(ctx, 0x10cf_0000, 100, 100);
            assert_eq!(host(ctx), Some(a));
            SetWindowLongA(ctx, HWND::from_raw(a), -16, 0x8000_0000); // WS_POPUP
            assert!(!IsWindowVisible(ctx, HWND::from_raw(a)));
            let b = window(ctx, 0x00cf_0000, 100, 100);
            ShowWindow(ctx, HWND::from_raw(b), 5);
            assert_eq!(host(ctx), Some(a));
            ShowWindow(ctx, HWND::from_raw(b), 0);
            ShowWindow(ctx, HWND::from_raw(a), 0);
            ShowWindow(ctx, HWND::from_raw(b), 5);
            assert_eq!(host(ctx), Some(b));
        },
    );
}
