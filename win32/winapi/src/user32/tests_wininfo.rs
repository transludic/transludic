//! GetWindowInfo and SetWindowPlacement. Expected values: Wine's dlls/user32/tests/win.c
//! test_window_info / verify_window_info (1255-1356: the WINDOWINFO agrees with GetWindowRect,
//! GetClientRect mapped to the screen, GetWindowLong, GetActiveWindow and GetClassLong(GCW_ATOM);
//! wCreatorVersion 0x0400 or 0x0500; cbSize ignored; a NULL window is ERROR_INVALID_WINDOW_HANDLE)
//! and test_SetWindowPlacement / test_window_placement (13171-13175: length 0 is
//! ERROR_INVALID_PARAMETER), with Microsoft's WINDOWPLACEMENT documentation (rcNormalPosition is
//! the restored window's rect; showCmd is shown); never this implementation's output.
// Test code ported from Wine (dlls/user32/tests/win.c), LGPL-2.1-or-later; attribution only.

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const INFO: u32 = 0x1_0100;
const INFO2: u32 = 0x1_0200;
const RC: u32 = 0x1_0300;
const WP: u32 = 0x1_0400;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

fn context() -> runtime::Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    ctx
}

fn create(ctx: &mut runtime::Context, ex: u32, style: u32, xywh: [i32; 4], parent: HWND) -> HWND {
    let [x, y, cx, cy] = xywh;
    let h = CreateWindowExA(
        ctx,
        ex,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(cx as u32),
        CW::from_abi(cy as u32),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

fn words(ctx: &runtime::Context, at: u32) -> [u32; 15] {
    ctx.memory.read(at)
}

/// win.c verify_window_info 1255-1302 (the border checks there are disabled: "broken" on
/// Windows), for `h`'s WINDOWINFO at INFO.
fn verify(ctx: &mut runtime::Context, h: HWND) {
    let info = words(ctx, INFO);
    assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
    let window: [u32; 4] = ctx.memory.read(RC);
    assert_eq!(info[1..5], window, "rcWindow");
    assert!(GetClientRect(ctx, h, Ptr::new(RC)));
    MapWindowPoints(ctx, h, HWND::null(), Ptr::new(RC), 2);
    let client: [u32; 4] = ctx.memory.read(RC);
    assert_eq!(info[5..9], client, "rcClient");
    assert_eq!(info[9], GetWindowLongA(ctx, h, -16), "dwStyle");
    // (Windows sets some undocumented extended styles: the mask is the test's.)
    assert_eq!(
        info[10] & !0xe000_0800,
        GetWindowLongA(ctx, h, -20),
        "dwExStyle"
    );
    let status = if GetActiveWindow(ctx) == h { 1 } else { 0 };
    assert_eq!(info[11], status, "dwWindowStatus");
    let atom = info[14] & 0xffff;
    let version = info[14] >> 16;
    assert_eq!(atom, GetClassLongA(ctx, h, -32), "atomWindowType");
    assert!(
        version == 0x0400 || version == 0x0500,
        "wCreatorVersion {version:#x}"
    );
}

/// win.c test_window_info 1306-1356.
fn window_info(ctx: &mut runtime::Context, h: HWND) {
    set_last_error(0xdeadbeef);
    assert!(!GetWindowInfo(ctx, HWND::null(), INFO));
    assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

    ctx.memory.write::<u32>(INFO, 60);
    assert!(GetWindowInfo(ctx, h, INFO));
    verify(ctx, h);

    // Identical calls agree, and cbSize (0, half, UINT_MAX) is ignored.
    let first = words(ctx, INFO);
    for cb in [60u32, 0, 30, u32::MAX] {
        ctx.memory.write::<[u32; 15]>(INFO2, [0xcccc_cccc; 15]);
        ctx.memory.write::<u32>(INFO2, cb);
        assert!(GetWindowInfo(ctx, h, INFO2), "cbSize {cb}");
        let second = words(ctx, INFO2);
        // (Wine's get_window_info leaves cbSize as it was.)
        assert_eq!(second[0], cb, "cbSize {cb} kept");
        assert_eq!(second[1..], first[1..], "cbSize {cb}");
    }
}

#[test]
fn get_window_info() {
    in_own_process(concat!(module_path!(), "::get_window_info"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        // A captioned popup (the frame makes rcClient differ from rcWindow), active, and a child
        // of it away from its client origin (rcClient in screen coordinates).
        let popup = create(
            ctx,
            0,
            WS_POPUP | WS_CAPTION | WS_VISIBLE,
            [30, 40, 200, 150],
            HWND::null(),
        );
        SetActiveWindow(ctx, popup);
        window_info(ctx, popup);
        let child = create(ctx, 0, WS_CHILD | WS_VISIBLE, [5, 7, 50, 60], popup);
        window_info(ctx, child);
        let tool = create(
            ctx,
            WS_EX_TOOLWINDOW,
            WS_POPUP | WS_CAPTION,
            [10, 10, 80, 80],
            HWND::null(),
        );
        window_info(ctx, tool);
    });
}

#[test]
fn set_window_placement() {
    in_own_process(concat!(module_path!(), "::set_window_placement"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let h = create(
            ctx,
            0,
            WS_POPUP | WS_CAPTION,
            [0, 0, 100, 100],
            HWND::null(),
        );
        // WINDOWPLACEMENT: length, flags, showCmd (SW_SHOWNORMAL), ptMinPosition,
        // ptMaxPosition, rcNormalPosition.
        let wp: [i32; 11] = [44, 0, 1, -1, -1, -1, -1, 20, 30, 220, 180];
        ctx.memory.write::<[i32; 11]>(WP, wp);
        assert!(SetWindowPlacement(ctx, h, WP));
        assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
        assert_eq!(
            ctx.memory.read::<[i32; 4]>(RC),
            [20, 30, 220, 180],
            "rcNormalPosition"
        );
        assert!(IsWindowVisible(ctx, h), "showCmd SW_SHOWNORMAL");

        // showCmd SW_SHOWMINIMIZED (2) minimizes; SW_HIDE (0) hides.
        ctx.memory.write::<i32>(WP + 8, 2);
        assert!(SetWindowPlacement(ctx, h, WP));
        assert!(IsIconic(ctx, h));
        ctx.memory.write::<i32>(WP + 8, 0);
        assert!(SetWindowPlacement(ctx, h, WP));
        assert!(!IsWindowVisible(ctx, h));

        // win.c 13171-13175: length 0 is ERROR_INVALID_PARAMETER.
        ctx.memory.write::<i32>(WP, 0);
        set_last_error(0xdeadbeef);
        assert!(!SetWindowPlacement(ctx, h, WP));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        // (Wine: a NULL WINDOWPLACEMENT and an invalid window are FALSE too.)
        ctx.memory.write::<i32>(WP, 44);
        assert!(!SetWindowPlacement(ctx, h, 0));
        assert!(!SetWindowPlacement(ctx, HWND::from_raw(0xdead), WP));
    });
}

/// Review r1 (1): the legacy host window (handle 1, no table window) is a window (IsWindow), so
/// GetWindowInfo succeeds on it, as Wine's get_window_info does for any window get_window_rects
/// knows. The host has no frame and its client area is at the screen origin, so rcWindow and
/// rcClient are both the 64x64 rect it was made with and the borders are 0.
#[test]
fn get_window_info_legacy_host() {
    in_own_process(
        concat!(module_path!(), "::get_window_info_legacy_host"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let host = create_host_window("t", 64, 64);
            assert!(IsWindow(ctx, host));
            ctx.memory.write::<[u32; 15]>(INFO, [0xcccc_cccc; 15]);
            ctx.memory.write::<u32>(INFO, 60);
            set_last_error(0xdeadbeef);
            assert!(GetWindowInfo(ctx, host, INFO), "error {}", last_error());
            let info = words(ctx, INFO);
            assert_eq!(info[1..5], [0, 0, 64, 64], "rcWindow");
            assert_eq!(info[5..9], [0, 0, 64, 64], "rcClient");
            assert_eq!(info[9], GetWindowLongA(ctx, host, -16), "dwStyle");
            assert_eq!(info[12..14], [0, 0], "cxWindowBorders, cyWindowBorders");
        },
    );
}

/// Review r1 (non-blocking): Wine's get_window_info checks the WINDOWINFO pointer first: NULL
/// is FALSE with no error of its own, whatever the window (window.c 2066 `!info ||`).
#[test]
fn get_window_info_null_info() {
    in_own_process(
        concat!(module_path!(), "::get_window_info_null_info"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let popup = create(ctx, 0, WS_POPUP, [0, 0, 50, 50], HWND::null());
            for h in [HWND::null(), popup] {
                set_last_error(0xdeadbeef);
                assert!(!GetWindowInfo(ctx, h, 0));
                assert_eq!(last_error(), 0xdeadbeef, "{h:?}");
            }
        },
    );
}

/// Review r1 (2): Wine's set_window_placement stores rcNormalPosition as the window's normal
/// rect (win32u window.c 3295) before show_window, and SW_SHOWNORMAL of a maximized window
/// restores to that rect (window_min_maximize, window.c 4893-4915 "Restore to normal
/// position"): a maximized window given SW_SHOWNORMAL ends up at rcNormalPosition, unmaximized.
#[test]
fn set_window_placement_restores_maximized() {
    in_own_process(
        concat!(module_path!(), "::set_window_placement_restores_maximized"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let h = create(
                ctx,
                0,
                WS_POPUP | WS_CAPTION | WS_VISIBLE,
                [0, 0, 100, 100],
                HWND::null(),
            );
            ShowWindow(ctx, h, 3); // SW_SHOWMAXIMIZED
            assert!(IsZoomed(ctx, h));
            let wp: [i32; 11] = [44, 0, 1, -1, -1, 0, 0, 20, 30, 220, 180];
            ctx.memory.write::<[i32; 11]>(WP, wp);
            assert!(SetWindowPlacement(ctx, h, WP));
            assert!(!IsZoomed(ctx, h), "SW_SHOWNORMAL restores");
            assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
            assert_eq!(
                ctx.memory.read::<[i32; 4]>(RC),
                [20, 30, 220, 180],
                "rcNormalPosition"
            );
        },
    );
}
