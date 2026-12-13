//! DefWindowProc's WM_MOVE carries the client area's origin (issue 1646). Wine:
//! dlls/win32u/defwnd.c handle_window_pos_changed (WM_MOVE lParam:
//! get_client_rect_rel(COORDS_PARENT)'s left/top).
// Expected behaviour from Wine's dlls/win32u sources and dlls/user32/tests/msg.c; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const WINDOWPOS: u32 = 0x1_0b00;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WM_MOVE: u32 = 0x3;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOCLIENTSIZE: u32 = 0x0800;

/// Each call: [msg, wParam, the WINDOWPOS flags for WM_WINDOWPOSCHANGED, else lParam].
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
            let third = if a[1] == WM_WINDOWPOSCHANGED {
                ctx.memory.read::<u32>(a[3].wrapping_add(24))
            } else {
                a[3]
            };
            calls.borrow_mut().push([a[1], a[2], third]);
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

fn create(ctx: &mut Context, style: u32) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"MoveClientTest\0");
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
        CW::from_abi(300),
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

/// Issue 1646: DefWindowProc's WM_MOVE has the client origin in parent (here screen)
/// coordinates, not the window's: for a captioned window, inside its frame and caption.
#[test]
fn wm_move_carries_the_client_origin() {
    in_own_process(
        concat!(module_path!(), "::wm_move_carries_the_client_origin"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_POPUP | WS_CAPTION | WS_VISIBLE);
            // The client origin: inside WS_DLGFRAME's frame (SM_CXDLGFRAME, SM_CYDLGFRAME: 3)
            // and below the caption (SM_CYCAPTION: 19), as AdjustWindowRect's rules for
            // WS_CAPTION (Microsoft docs; Wine: dlls/win32u/defwnd.c adjust_window_rect; the
            // metrics are Wine's defaults, the Windows 9x/2000 classic ones).
            let (cx, cy) = (100 + 3, 100 + 3 + 19);
            let r = window_rect(ctx, hwnd);
            assert_eq!((r[0], r[1]), (100, 100));
            let pos: [u32; 7] = [
                hwnd.to_raw(),
                0,
                r[0] as u32,
                r[1] as u32,
                r[2].wrapping_sub(r[0]) as u32,
                r[3].wrapping_sub(r[1]) as u32,
                SWP_NOCLIENTSIZE,
            ];
            ctx.memory.write(WINDOWPOS, pos);
            calls.borrow_mut().clear();
            let msg = <Result<WM, u32> as FromABIParam>::from_abi(WM_WINDOWPOSCHANGED);
            DefWindowProcA(ctx, hwnd, msg, 0, WINDOWPOS);
            let want = ((cy as u32) & 0xffff) << 16 | ((cx as u32) & 0xffff);
            assert_eq!(*calls.borrow(), [[WM_MOVE, 0, want]]);
        },
    );
}

/// Issue 1664: CreateWindowEx's WM_MOVE has the client origin too (Wine: dlls/win32u/window.c
/// create_window: get_client_rect_rel(COORDS_PARENT), then WM_SIZE and WM_MOVE with its
/// left/top). Wine's metrics: SM_CXDLGFRAME 3, SM_CYDLGFRAME 3, SM_CYCAPTION 19.
#[test]
fn create_wm_move_carries_the_client_origin() {
    in_own_process(
        concat!(module_path!(), "::create_wm_move_carries_the_client_origin"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_POPUP | WS_CAPTION);
            assert!(!hwnd.is_null());
            let moves: Vec<[u32; 3]> = calls
                .borrow()
                .iter()
                .copied()
                .filter(|c| c[0] == WM_MOVE)
                .collect();
            let want = (100 + 3 + 19) << 16 | (100 + 3);
            assert_eq!(moves, [[WM_MOVE, 0, want]]);
        },
    );
}
