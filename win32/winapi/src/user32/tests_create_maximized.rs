//! CreateWindowEx with WS_MAXIMIZE maximizes the new window: after WM_SIZE and WM_MOVE it asks
//! WM_GETMINMAXINFO and moves to the maximized rect with SetWindowPos(SWP_NOACTIVATE |
//! SWP_FRAMECHANGED | SWP_STATECHANGED). Expected values ported from Wine's
//! dlls/user32/tests/msg.c test_showwindow "Test 3" (WmCreateMaxPopupSeq, IsZoomed) and the
//! maximized rect of Wine's dlls/win32u/window.c get_min_max_info (the work area, here the
//! screen, grown by the frame of the style without WS_BORDER when it has WS_CAPTION). DirectDraw's
//! ddraw1.c test_wndproc (2597) needs it: its WS_MAXIMIZE | WS_CAPTION window then gets WM_MOVE
//! from SetCooperativeLevel's move to (0, 0).
// Test code ported from Wine (dlls/user32/tests/msg.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const WS_POPUP: u32 = 0x8000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WM_SIZE: u32 = 0x5;
const WM_MOVE: u32 = 0x3;
const WM_CREATE: u32 = 0x1;
const WM_GETMINMAXINFO: u32 = 0x24;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_FRAMECHANGED: u32 = 0x20;
const SWP_STATECHANGED: u32 = 0x8000;

/// Each call: [msg, wParam, the WINDOWPOS flags for WM_WINDOWPOSCHANGING/CHANGED].
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 3]>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let flags = if matches!(a[1], WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED) {
                ctx.memory.read::<u32>(a[3].wrapping_add(24))
            } else {
                0
            };
            calls.borrow_mut().push([a[1], a[2], flags]);
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

fn create(ctx: &mut Context, style: u32) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"MaxCreateTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        100,
        100,
        CW::from_abi(200),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

fn window_rect(ctx: &mut Context, hwnd: HWND) -> [i32; 4] {
    assert!(GetWindowRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    ctx.memory.read(RC)
}

#[test]
fn maximized_popup_takes_the_screen() {
    in_own_process(
        concat!(module_path!(), "::maximized_popup_takes_the_screen"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_POPUP | WS_MAXIMIZE);
            assert!(!hwnd.is_null());
            assert!(IsZoomed(ctx, hwnd));
            let (sw, sh) = (GetSystemMetrics(ctx, 0), GetSystemMetrics(ctx, 1));
            assert_eq!(window_rect(ctx, hwnd), [0, 0, sw, sh]);

            // WmCreateMaxPopupSeq after WM_CREATE: WM_SIZE (SIZE_RESTORED), WM_MOVE, then
            // WM_GETMINMAXINFO and the SetWindowPos's WM_WINDOWPOSCHANGING ... CHANGED.
            let calls = calls.borrow();
            let at = calls
                .iter()
                .position(|c| c[0] == WM_CREATE)
                .expect("WM_CREATE");
            let after: Vec<u32> = calls[at + 1..].iter().map(|c| c[0]).collect();
            let want = [WM_SIZE, WM_MOVE, WM_GETMINMAXINFO, WM_WINDOWPOSCHANGING];
            assert_eq!(after.get(..4), Some(&want[..]), "{after:x?}");
            assert_eq!(calls[at + 1][1], 0); // SIZE_RESTORED
            let changing = calls[at + 4][2];
            let want_flags = SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_STATECHANGED;
            assert_eq!(changing & want_flags, want_flags, "{changing:#x}");
            assert!(after.contains(&WM_WINDOWPOSCHANGED));
        },
    );
}

#[test]
fn maximized_caption_window_overhangs_the_screen_by_its_frame() {
    in_own_process(
        concat!(
            module_path!(),
            "::maximized_caption_window_overhangs_the_screen_by_its_frame"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            // ddraw1.c test_wndproc's window: WS_MAXIMIZE | WS_CAPTION.
            let hwnd = create(ctx, WS_MAXIMIZE | WS_CAPTION);
            assert!(IsZoomed(ctx, hwnd));
            let (sw, sh) = (GetSystemMetrics(ctx, 0), GetSystemMetrics(ctx, 1));
            // get_min_max_info: WS_CAPTION less WS_BORDER is WS_DLGFRAME's frame.
            let (fx, fy) = (GetSystemMetrics(ctx, 7), GetSystemMetrics(ctx, 8));
            assert_eq!(
                window_rect(ctx, hwnd),
                [-fx, -fy, sw.wrapping_add(fx), sh.wrapping_add(fy)]
            );
        },
    );
}
