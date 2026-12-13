//! DefWindowProc's WM_WINDOWPOSCHANGING (issue 1664): unless SWP_NOSIZE, a resizable
//! (WS_THICKFRAME) or overlapped window asks WM_GETMINMAXINFO and the new size is held within
//! its ptMaxTrackSize and, unless minimized, ptMinTrackSize. Wine: dlls/win32u/defwnd.c
//! handle_window_pos_changing; dlls/user32/tests/msg.c WmShowMaxOverlappedSeq,
//! WmShowRestoreMaxOverlappedSeq ({ WM_GETMINMAXINFO, sent|defwinproc } after
//! WM_WINDOWPOSCHANGING).
// Expected behaviour from Wine's dlls/win32u sources and dlls/user32/tests/msg.c; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WINDOWPOS: u32 = 0x1_0b00;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_GETMINMAXINFO: u32 = 0x24;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOSIZE: u32 = 0x1;

/// The messages the procedure got.
type Calls = std::rc::Rc<std::cell::RefCell<Vec<u32>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// The procedure answers WM_GETMINMAXINFO with a min track size of 200x150 and a max track
/// size of 400x300.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push(a[1]);
            if a[1] == WM_GETMINMAXINFO {
                ctx.memory
                    .write::<[i32; 4]>(a[3].wrapping_add(24), [200, 150, 400, 300]);
            }
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

fn create(ctx: &mut Context, style: u32) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"PosChangingTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        10,
        10,
        CW::from_abi(300),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// DefWindowProcA(WM_WINDOWPOSCHANGING) on a WINDOWPOS of this size and flags: the messages it
/// sent and the size it left.
fn changing(
    ctx: &mut Context,
    calls: &Calls,
    hwnd: HWND,
    size: [i32; 2],
    flags: u32,
) -> (Vec<u32>, [i32; 2]) {
    let pos: [u32; 7] = [
        hwnd.to_raw(),
        0,
        10,
        10,
        size[0] as u32,
        size[1] as u32,
        flags,
    ];
    ctx.memory.write(WINDOWPOS, pos);
    calls.borrow_mut().clear();
    let msg = <Result<WM, u32> as FromABIParam>::from_abi(WM_WINDOWPOSCHANGING);
    assert_eq!(DefWindowProcA(ctx, hwnd, msg, 0, WINDOWPOS), 0);
    let p: [i32; 7] = ctx.memory.read(WINDOWPOS);
    (calls.borrow().clone(), [p[4], p[5]])
}

#[test]
fn overlapped_window_size_is_held_to_its_track_sizes() {
    in_own_process(
        concat!(
            module_path!(),
            "::overlapped_window_size_is_held_to_its_track_sizes"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW);
            assert!(!hwnd.is_null());
            let (sent, size) = changing(ctx, &calls, hwnd, [1000, 1], 0);
            assert_eq!(sent, [WM_GETMINMAXINFO]);
            assert_eq!(size, [400, 150]);
            let (sent, size) = changing(ctx, &calls, hwnd, [10, 1000], 0);
            assert_eq!(sent, [WM_GETMINMAXINFO]);
            assert_eq!(size, [200, 300]);
            // SWP_NOSIZE: nothing asked, the size left alone.
            let (sent, size) = changing(ctx, &calls, hwnd, [1000, 1], SWP_NOSIZE);
            assert!(sent.is_empty(), "{sent:x?}");
            assert_eq!(size, [1000, 1]);
        },
    );
}

/// A popup without WS_THICKFRAME isn't held (nor asked).
#[test]
fn fixed_popup_size_is_left_alone() {
    in_own_process(
        concat!(module_path!(), "::fixed_popup_size_is_left_alone"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_POPUP);
            assert!(!hwnd.is_null());
            let (sent, size) = changing(ctx, &calls, hwnd, [1000, 1], 0);
            assert!(sent.is_empty(), "{sent:x?}");
            assert_eq!(size, [1000, 1]);
        },
    );
}

/// A maximized window's rect (ptMaxSize: the parent's client area grown by the frame, without
/// the caption: get_min_max_info's adjusted style drops WS_BORDER) fits within the max track
/// size, so DefWindowProc's WM_WINDOWPOSCHANGING doesn't cut a maximize (Wine:
/// dlls/win32u/window.c get_min_max_info; Wine's 640x480 metrics: ptMaxSize 648x488,
/// SM_CXMAXTRACK x SM_CYMAXTRACK 652x492).
#[test]
fn max_size_fits_the_max_track_size() {
    in_own_process(
        concat!(module_path!(), "::max_size_fits_the_max_track_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            // (The procedure leaves the MINMAXINFO alone.)
            let c = calls.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    c.borrow_mut().push(a[1]);
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            // Literals for a 640x480 screen, not our own metrics (review u32cov5 round 1): a
            // WS_OVERLAPPEDWINDOW's 4-pixel frame gives ptMaxSize 648x488 at -4,-4, and
            // ptMaxTrackSize is SM_CXMAXTRACK/SM_CYMAXTRACK, the screen + 12: 652x492.
            crate::user32::set_mode(Some((640, 480, 32)));
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW);
            assert!(!hwnd.is_null());
            let [_, _, max_w, max_h, max_x, max_y, _, _, track_w, track_h] =
                crate::user32::wnd::min_max_info(ctx, hwnd.to_raw());
            assert_eq!([max_x, max_y, max_w, max_h], [-4, -4, 648, 488]);
            assert_eq!([track_w, track_h], [652, 492]);
        },
    );
}
