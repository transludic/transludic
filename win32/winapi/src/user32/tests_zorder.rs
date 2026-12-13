//! Sibling z-order from SetWindowPos's hWndInsertAfter (issue 1565). Ported from Wine's
//! dlls/user32/tests/dialog.c test_GetDlgItem (the first child created is the top one; after
//! SetWindowPos(child1, child2, ..., SWP_NOMOVE) child2 is), plus HWND_TOP, HWND_BOTTOM and
//! SWP_NOZORDER (Windows' documented SetWindowPos z-order flags), and Wine's set_window_pos
//! sibling checks (dlls/win32u/window.c).
// provenance: wine-data dlls/user32/tests/dialog.c test_GetDlgItem (test expectations)

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const HWND_TOP: u32 = 0;
const HWND_BOTTOM: u32 = 1;
const HWND_TOPMOST: u32 = 0xffff_ffff;
const GW_HWNDLAST: u32 = 1;
const GW_HWNDNEXT: u32 = 2;
const GW_HWNDPREV: u32 = 3;

fn create(ctx: &mut runtime::Context, style: u32, parent: HWND) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"button\0");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

fn order(ctx: &mut runtime::Context, parent: HWND) -> Vec<u32> {
    let mut v = Vec::new();
    let mut h = GetTopWindow(ctx, parent.to_raw());
    while h != 0 && v.len() < 16 {
        v.push(h);
        h = GetWindow(ctx, h, GW_HWNDNEXT);
    }
    v
}

#[test]
fn set_window_pos_z_order() {
    in_own_process(concat!(module_path!(), "::set_window_pos_z_order"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        let parent = create(ctx, WS_VISIBLE, HWND::null());
        assert!(!parent.is_null());
        let c1 = create(ctx, WS_VISIBLE | WS_CHILD, parent);
        let c2 = create(ctx, WS_VISIBLE | WS_CHILD, parent);
        let c3 = create(ctx, WS_VISIBLE | WS_CHILD, parent);
        let (c1, c2, c3) = (c1.to_raw(), c2.to_raw(), c3.to_raw());
        // New children go below their siblings.
        assert_eq!(order(ctx, parent), [c1, c2, c3]);
        // dialog.c test_GetDlgItem: after child2.
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c1),
            c2,
            0,
            0,
            0,
            0,
            SWP_NOMOVE
        ));
        assert_eq!(GetTopWindow(ctx, parent.to_raw()), c2, "child2 is top");
        assert_eq!(order(ctx, parent), [c2, c1, c3]);
        assert_eq!(GetWindow(ctx, c1, GW_HWNDPREV), c2);
        // SWP_NOZORDER: hWndInsertAfter is ignored.
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c3),
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER
        ));
        assert_eq!(order(ctx, parent), [c2, c1, c3]);
        // HWND_TOP and HWND_BOTTOM.
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c3),
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE
        ));
        assert_eq!(order(ctx, parent), [c3, c2, c1]);
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c3),
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE
        ));
        assert_eq!(order(ctx, parent), [c2, c1, c3]);
        assert_eq!(GetWindow(ctx, c2, GW_HWNDLAST), c3);
        // After the bottom one: last.
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c2),
            c3,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE
        ));
        assert_eq!(order(ctx, parent), [c1, c3, c2]);
        // A new child still goes to the bottom.
        let c4 = create(ctx, WS_VISIBLE | WS_CHILD, parent).to_raw();
        assert_eq!(order(ctx, parent), [c1, c3, c2, c4]);
        let before = order(ctx, parent);
        let flags = SWP_NOMOVE | SWP_NOSIZE;
        // hWndInsertAfter that isn't a window: FALSE, ERROR_INVALID_WINDOW_HANDLE.
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(!SetWindowPos(
            ctx,
            HWND::from_raw(c4),
            0xdead_0000,
            0,
            0,
            0,
            0,
            flags
        ));
        assert_eq!(crate::kernel32::last_error(), 1400);
        assert_eq!(order(ctx, parent), before);
        // Another parent's child: TRUE, nothing done.
        let other = create(ctx, WS_VISIBLE, HWND::null());
        let o1 = create(ctx, WS_VISIBLE | WS_CHILD, other).to_raw();
        assert!(SetWindowPos(ctx, HWND::from_raw(c4), o1, 0, 0, 0, 0, flags));
        assert_eq!(order(ctx, parent), before);
        // HWND_TOPMOST: to the top.
        assert!(SetWindowPos(
            ctx,
            HWND::from_raw(c2),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            flags
        ));
        assert_eq!(order(ctx, parent), [c2, c1, c3, c4]);
        // Top-level windows: a new one goes above the others, after HWND_BOTTOM too.
        let top = order(ctx, HWND::null());
        assert_eq!(top.first(), Some(&other.to_raw()));
        assert!(SetWindowPos(ctx, other, HWND_BOTTOM, 0, 0, 0, 0, flags));
        assert_eq!(order(ctx, HWND::null()).last(), Some(&other.to_raw()));
        let newest = create(ctx, WS_VISIBLE, HWND::null()).to_raw();
        assert_eq!(GetTopWindow(ctx, 0), newest);
        assert_eq!(order(ctx, HWND::null()).last(), Some(&other.to_raw()));
        assert!(DestroyWindow(ctx, parent));
    });
}
