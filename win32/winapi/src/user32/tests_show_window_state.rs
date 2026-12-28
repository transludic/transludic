//! ShowWindow's minimize, maximize and restore go through SetWindowPos with SWP_STATECHANGED
//! (issue 1644): WM_WINDOWPOSCHANGING and WM_WINDOWPOSCHANGED are sent, so DefWindowProc sends
//! WM_SIZE(SIZE_MINIMIZED/MAXIMIZED/RESTORED). Expected flags ported from Wine's
//! dlls/user32/tests/msg.c WmShowMinOverlappedSeq, WmShowMaxOverlappedSeq and
//! WmShowRestoreMinOverlappedSeq (Wine: dlls/win32u/window.c show_window, window_min_maximize).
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
const WINDOWPOS: u32 = 0x1_0b00;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_SIZE: u32 = 0x5;
const WM_ACTIVATE: u32 = 0x6;
const WM_GETMINMAXINFO: u32 = 0x24;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_FRAMECHANGED: u32 = 0x20;
const SWP_SHOWWINDOW: u32 = 0x40;
const SWP_STATECHANGED: u32 = 0x8000;
const SIZE_RESTORED: u32 = 0;
const SIZE_MINIMIZED: u32 = 1;
const SIZE_MAXIMIZED: u32 = 2;
const SW_SHOW: u32 = 5;
const SW_SHOWMAXIMIZED: u32 = 3;
const SW_MINIMIZE: u32 = 6;
const SW_RESTORE: u32 = 9;

/// Each call: [msg, wParam, the WINDOWPOS flags for WM_WINDOWPOSCHANGING/CHANGED, else lParam].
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
            let third = if matches!(a[1], WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED) {
                ctx.memory.read::<u32>(a[3].wrapping_add(24))
            } else {
                a[3]
            };
            calls.borrow_mut().push([a[1], a[2], third]);
            ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
        }))
    });
}

fn create(ctx: &mut Context, style: u32) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"ShowStateTest\0");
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

/// A shown popup that takes the host canvas (wnd.rs take_host_window), before the window
/// under test.
fn host_decoy(ctx: &mut Context) {
    const WS_POPUP: u32 = 0x8000_0000;
    let decoy = create(ctx, WS_POPUP);
    assert!(!decoy.is_null());
    ShowWindow(ctx, decoy, SW_SHOW);
}

/// The WINDOWPOS flags of the first `msg` (WM_WINDOWPOSCHANGING/CHANGED) recorded.
fn pos_flags(calls: &Calls, msg: u32) -> u32 {
    let calls = calls.borrow();
    let c = calls.iter().find(|c| c[0] == msg);
    c.unwrap_or_else(|| panic!("no {msg:#x} in {:x?}", *calls))[2]
}

/// DefWindowProc's answer to a WM_WINDOWPOSCHANGED with these flags: the [msg, wParam, lParam]
/// it sends. (Test callbacks don't nest, so the test hands DefWindowProc the message.)
fn def_pos_changed(ctx: &mut Context, calls: &Calls, hwnd: HWND, flags: u32) -> Vec<[u32; 3]> {
    assert!(GetWindowRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    let r: [i32; 4] = ctx.memory.read(RC);
    let pos: [u32; 7] = [
        hwnd.to_raw(),
        0,
        r[0] as u32,
        r[1] as u32,
        r[2].wrapping_sub(r[0]) as u32,
        r[3].wrapping_sub(r[1]) as u32,
        flags,
    ];
    ctx.memory.write(WINDOWPOS, pos);
    calls.borrow_mut().clear();
    let msg = <Result<WM, u32> as FromABIParam>::from_abi(WM_WINDOWPOSCHANGED);
    DefWindowProcA(ctx, hwnd, msg, 0, WINDOWPOS);
    calls.borrow().clone()
}

fn size_msgs(sent: &[[u32; 3]]) -> Vec<[u32; 3]> {
    sent.iter().copied().filter(|c| c[0] == WM_SIZE).collect()
}

fn client_size(ctx: &mut Context, hwnd: HWND) -> u32 {
    assert!(GetClientRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    let r: [i32; 4] = ctx.memory.read(RC);
    ((r[3] - r[1]) as u32) << 16 | (r[2] - r[0]) as u32
}

#[test]
fn minimize_and_restore_send_state_changed() {
    in_own_process(
        concat!(module_path!(), "::minimize_and_restore_send_state_changed"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
            let restored = client_size(ctx, hwnd);
            assert_ne!(restored, 0);

            // WmShowMinOverlappedSeq: SWP_NOCOPYBITS|SWP_SHOWWINDOW|SWP_FRAMECHANGED|
            // SWP_NOACTIVATE|SWP_STATECHANGED (show_window adds SWP_NOZORDER for SW_MINIMIZE).
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_MINIMIZE);
            assert!(IsIconic(ctx, hwnd));
            let want = SWP_SHOWWINDOW
                | SWP_FRAMECHANGED
                | SWP_NOACTIVATE
                | SWP_NOZORDER
                | SWP_STATECHANGED;
            let changing = pos_flags(&calls, WM_WINDOWPOSCHANGING);
            assert_eq!(changing & want, want, "{changing:#x}");
            let changed = pos_flags(&calls, WM_WINDOWPOSCHANGED);
            assert_ne!(changed & SWP_STATECHANGED, 0, "{changed:#x}");
            // WM_SIZE(SIZE_MINIMIZED, 0).
            let sent = def_pos_changed(ctx, &calls, hwnd, changed);
            assert_eq!(size_msgs(&sent), [[WM_SIZE, SIZE_MINIMIZED, 0]]);

            // WmShowRestoreMinOverlappedSeq: SWP_FRAMECHANGED|SWP_STATECHANGED, then
            // WM_SIZE(SIZE_RESTORED) with the restored client size.
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_RESTORE);
            assert!(!IsIconic(ctx, hwnd));
            let want = SWP_FRAMECHANGED | SWP_STATECHANGED;
            let changing = pos_flags(&calls, WM_WINDOWPOSCHANGING);
            assert_eq!(changing & want, want, "{changing:#x}");
            let changed = pos_flags(&calls, WM_WINDOWPOSCHANGED);
            assert_ne!(changed & SWP_STATECHANGED, 0, "{changed:#x}");
            let sent = def_pos_changed(ctx, &calls, hwnd, changed);
            assert_eq!(size_msgs(&sent), [[WM_SIZE, SIZE_RESTORED, restored]]);
        },
    );
}

#[test]
fn show_maximized_sends_state_changed_and_activates_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::show_maximized_sends_state_changed_and_activates_once"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            // Another window shown first holds the host canvas, so this one's activation is
            // the sent one (the host window's is posted: activate.rs activate_shown).
            host_decoy(ctx);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW);
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            assert!(IsZoomed(ctx, hwnd));
            // WmShowMaxOverlappedSeq: SWP_SHOWWINDOW|SWP_FRAMECHANGED|SWP_STATECHANGED, no
            // SWP_NOACTIVATE; the window activated once.
            let want = SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_STATECHANGED;
            let changing = pos_flags(&calls, WM_WINDOWPOSCHANGING);
            assert_eq!(changing & want, want, "{changing:#x}");
            assert_eq!(changing & SWP_NOACTIVATE, 0, "{changing:#x}");
            let activates = calls
                .borrow()
                .iter()
                .filter(|c| c[0] == WM_ACTIVATE && c[1] != 0)
                .count();
            assert_eq!(activates, 1, "{:x?}", calls.borrow());
            assert_eq!(GetActiveWindow(ctx), hwnd);
            let changed = pos_flags(&calls, WM_WINDOWPOSCHANGED);
            let sent = def_pos_changed(ctx, &calls, hwnd, changed);
            let size = size_msgs(&sent);
            assert_eq!(size.len(), 1, "{sent:x?}");
            assert_eq!(size[0][1], SIZE_MAXIMIZED);
        },
    );
}

/// No state change, nothing to do (show_window's `goto done`): SW_SHOW of a shown window and
/// SW_SHOWMAXIMIZED of a shown maximized one send no WM_WINDOWPOSCHANGING.
#[test]
fn no_state_change_sends_no_window_pos() {
    in_own_process(
        concat!(module_path!(), "::no_state_change_sends_no_window_pos"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_SHOW);
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            let pos = calls
                .borrow()
                .iter()
                .filter(|c| matches!(c[0], WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED))
                .count();
            assert_eq!(pos, 0, "{:x?}", calls.borrow());
        },
    );
}

/// Issue 1664: show_window's one SetWindowPos does the activation, between
/// WM_WINDOWPOSCHANGING and WM_WINDOWPOSCHANGED (Wine: dlls/win32u/window.c set_window_pos ->
/// set_foreground_window before WM_WINDOWPOSCHANGED), and a maximize asks WM_GETMINMAXINFO
/// first (window_min_maximize -> get_min_max_info). WmShowMaxOverlappedSeq: WM_GETMINMAXINFO,
/// WM_WINDOWPOSCHANGING, ... WM_ACTIVATE ..., WM_WINDOWPOSCHANGED.
#[test]
fn show_maximized_activates_between_changing_and_changed() {
    in_own_process(
        concat!(
            module_path!(),
            "::show_maximized_activates_between_changing_and_changed"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            // Another window shown first holds the host canvas, so this one's activation is
            // the sent one (the host window's is posted: activate.rs activate_shown).
            host_decoy(ctx);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW);
            calls.borrow_mut().clear();
            ShowWindow(ctx, hwnd, SW_SHOWMAXIMIZED);
            let order: Vec<u32> = calls
                .borrow()
                .iter()
                // (WM_ACTIVATE(WA_INACTIVE) to the decoy left out.)
                .filter(|c| c[0] != WM_ACTIVATE || c[1] != 0)
                .map(|c| c[0])
                .filter(|&m| {
                    matches!(
                        m,
                        WM_GETMINMAXINFO | WM_WINDOWPOSCHANGING | WM_ACTIVATE | WM_WINDOWPOSCHANGED
                    )
                })
                .collect();
            assert_eq!(
                order,
                [
                    WM_GETMINMAXINFO,
                    WM_WINDOWPOSCHANGING,
                    WM_ACTIVATE,
                    WM_WINDOWPOSCHANGED
                ],
                "{:x?}",
                calls.borrow()
            );
            assert_eq!(GetActiveWindow(ctx), hwnd);
        },
    );
}
