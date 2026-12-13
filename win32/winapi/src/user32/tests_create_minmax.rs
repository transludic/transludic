//! CreateWindowEx's WM_GETMINMAXINFO (issue 1447). Wine: dlls/win32u/window.c
//! NtUserCreateWindowEx sends it (get_min_max_info, defaults filled before the send) to a
//! WS_THICKFRAME window or one that's neither WS_POPUP nor WS_CHILD, before WM_NCCREATE, and
//! keeps cx/cy within ptMinTrackSize..ptMaxTrackSize. Expected values: Wine's test,
//! dlls/user32/tests/win.c test_CreateWindow 6984-7025 (minmax_wnd_proc: a child's max track
//! 200x200 cuts a larger window to it) and test_thick_child_size; the defaults from
//! get_min_max_info (SM_CXMINTRACK/SM_CYMINTRACK for a framed window, SM_CXMAXTRACK/SM_CYMAXTRACK).
// Test code ported from Wine (dlls/user32/tests/win.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_GETMINMAXINFO: u32 = 0x0024;

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;

/// Each call: [hwnd, msg] and, for WM_GETMINMAXINFO, the MINMAXINFO it was given (10 LONGs).
type Calls = std::rc::Rc<std::cell::RefCell<Vec<(u32, u32, [i32; 10])>>>;

/// minmax_wnd_proc: a child window's MINMAXINFO is set (max track 200x200, min track
/// 100x100); any other window's is left as given.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let mut info = [0i32; 10];
            if a[1] == WM_GETMINMAXINFO {
                info = ctx.memory.read(a[3]);
                let style = GetWindowLongA(ctx, HWND::from_raw(a[0]), -16);
                if style & WS_CHILD != 0 {
                    let set: [i32; 10] = [0, 0, 400, 400, 300, 300, 100, 100, 200, 200];
                    ctx.memory.write(a[3], set);
                }
            }
            calls.borrow_mut().push((a[0], a[1], info));
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE || a[1] == WM_GETMINMAXINFO);
        }))
    });
}

fn register(ctx: &mut Context) -> u32 {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"MinMax_WndClass\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
    name
}

fn create(ctx: &mut Context, class: u32, style: u32, xywh: [i32; 4], parent: HWND) -> HWND {
    let [x, y, cx, cy] = xywh;
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(cx as u32),
        CW::from_abi(cy as u32),
        parent,
        if parent.is_null() { 0 } else { 1 },
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

fn size(ctx: &mut Context, h: HWND) -> [i32; 2] {
    assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
    let [l, t, r, b]: [i32; 4] = ctx.memory.read(RC);
    [r - l, b - t]
}

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

#[test]
fn creation_clamps_to_the_track_size() {
    in_own_process(
        concat!(module_path!(), "::creation_clamps_to_the_track_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let class = register(ctx);
            let frame = WS_CAPTION | WS_SYSMENU | WS_THICKFRAME;
            let parent = create(ctx, class, frame, [0, 0, 100, 100], HWND::null());
            // win.c 7008-7024: a thick-frame child larger than its max track size is cut to it.
            let big = create(ctx, class, WS_CHILD | frame, [-200, -200, 500, 500], parent);
            assert_eq!(size(ctx, big), [200, 200]);
            // ... and one smaller than its min track size is grown to it.
            let small = create(ctx, class, WS_CHILD | frame, [0, 0, 20, 20], parent);
            assert_eq!(size(ctx, small), [100, 100]);
            // Without WS_THICKFRAME a child gets no WM_GETMINMAXINFO and keeps its size.
            let plain = create(ctx, class, WS_CHILD | WS_CAPTION, [0, 0, 500, 500], parent);
            assert_eq!(size(ctx, plain), [500, 500]);
            let popup = create(ctx, class, WS_POPUP, [0, 0, 5000, 5000], HWND::null());
            assert_eq!(size(ctx, popup), [5000, 5000]);
            let calls = calls.borrow();
            let got = |h: HWND| -> Vec<u32> {
                calls
                    .iter()
                    .filter(|c| {
                        c.0 == h.to_raw() && (c.1 == WM_GETMINMAXINFO || c.1 == WM_NCCREATE)
                    })
                    .map(|c| c.1)
                    .collect()
            };
            // Sent once, before WM_NCCREATE (Wine: create_window's order).
            for h in [parent, big, small] {
                assert_eq!(got(h), [WM_GETMINMAXINFO, WM_NCCREATE], "{h:?}");
            }
            for h in [plain, popup] {
                assert_eq!(got(h), [WM_NCCREATE], "{h:?}");
            }
            // get_min_max_info's defaults for the top-level captioned window, filled in before
            // the send: min track SM_CXMINTRACK x SM_CYMINTRACK, max track SM_CXMAXTRACK x
            // SM_CYMAXTRACK.
            let info = calls
                .iter()
                .find(|c| c.0 == parent.to_raw() && c.1 == WM_GETMINMAXINFO)
                .unwrap()
                .2;
            let mut m = |i| GetSystemMetrics(ctx, i);
            assert_eq!(info[6..10], [m(34), m(35), m(59), m(60)]);
        },
    );
}
