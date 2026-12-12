//! TrackPopupMenu and SetMenuItemBitmaps. Expected values come from Wine's test
//! (dlls/user32/tests/menu.c test_menu_trackpopupmenu) and implementation
//! (dlls/win32u/menu.c NtUserTrackPopupMenuEx, init_tracking, track_menu's end, exit_tracking;
//! dlls/user32/menu.c SetMenuItemBitmaps), never from this implementation's output.

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MF_BYPOSITION: u32 = 0x400;
const MF_CHECKED: u32 = 0x8;
const TPM_RETURNCMD: u32 = 0x100;
const TPM_NONOTIFY: u32 = 0x80;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

type Log = Rc<RefCell<Vec<(u32, u32, u32, u32)>>>;

/// A class whose procedure is CALLBACK_4, logging (hwnd, msg, wParam, lParam).
fn class(ctx: &mut Context) -> (u32, Log) {
    let name = cstr(ctx, STR, "TrackClass");
    let wcx = STR + 0x100;
    ctx.memory.write::<[u32; 12]>(
        wcx,
        [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0],
    );
    assert_ne!(RegisterClassExA(ctx, wcx), 0);
    let log: Log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            l.borrow_mut().push((a[0], a[1], a[2], a[3]));
            // TRUE to WM_NCCREATE so the window is made; 0 otherwise.
            ctx.cpu.regs.eax = u32::from(a[1] == 0x0081);
        }))
    });
    (name, log)
}

/// A window of that class.
fn window(ctx: &mut Context) -> (HWND, Log) {
    let (name, log) = class(ctx);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        0x1000_0000,
        0,
        0,
        CW::from_abi(200),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    log.borrow_mut().clear();
    (hwnd, log)
}

/// The owner's messages for a popup dismissed at once (win32u/menu.c): init_tracking's
/// WM_ENTERMENULOOP(TRUE), WM_SETCURSOR(owner, HTCAPTION) and WM_INITMENU; WM_INITMENUPOPUP;
/// track_menu's end: WM_UNINITMENUPOPUP, WM_MENUSELECT(MAKEWPARAM(0, 0xffff), 0); exit_tracking's
/// WM_EXITMENULOOP(TRUE).
fn dismissed(hwnd: u32, menu: u32) -> Vec<(u32, u32, u32, u32)> {
    vec![
        (hwnd, 0x0211, 1, 0),
        (hwnd, 0x0020, hwnd, 2),
        (hwnd, 0x0116, menu, 0),
        (hwnd, 0x0117, menu, 0),
        (hwnd, 0x0125, menu, 0),
        (hwnd, 0x011f, 0xffff_0000, 0),
        (hwnd, 0x0212, 1, 0),
    ]
}

/// An empty popup (win32u/menu.c track_menu returns FALSE before its loop; issue 1435): no
/// WM_MENUSELECT, and NtUserTrackPopupMenuEx's WM_UNINITMENUPOPUP comes after exit_tracking's
/// WM_EXITMENULOOP, the menu window being still there.
fn dismissed_empty(hwnd: u32, menu: u32) -> Vec<(u32, u32, u32, u32)> {
    vec![
        (hwnd, 0x0211, 1, 0),
        (hwnd, 0x0020, hwnd, 2),
        (hwnd, 0x0116, menu, 0),
        (hwnd, 0x0117, menu, 0),
        (hwnd, 0x0212, 1, 0),
        (hwnd, 0x0125, menu, 0),
    ]
}

/// test_menu_trackpopupmenu: a NULL menu and a window handle as the menu fail with
/// ERROR_INVALID_MENU_HANDLE, a NULL owner with ERROR_INVALID_WINDOW_HANDLE, all with no
/// WM_INITMENUPOPUP/WM_ENTERMENULOOP/WM_INITMENU; a good call returns 0 (dismissed), clears
/// the last error and sends all three.
#[test]
fn track_popup_menu_errors_and_notifications() {
    in_own_process(
        concat!(
            module_path!(),
            "::track_popup_menu_errors_and_notifications"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (hwnd, log) = window(ctx);
            let menu = CreatePopupMenu(ctx);
            let msgs = |log: &Log| log.borrow().iter().map(|m| m.1).collect::<Vec<_>>();
            for bad in [0, hwnd.to_raw()] {
                set_last_error(0xdead_beef);
                assert_eq!(
                    TrackPopupMenu(ctx, bad, TPM_RETURNCMD, 100, 100, 0, hwnd, 0),
                    0
                );
                assert_eq!(last_error(), 1401, "ERROR_INVALID_MENU_HANDLE");
                assert!(msgs(&log).is_empty());
            }
            set_last_error(0xdead_beef);
            assert_eq!(
                TrackPopupMenu(ctx, menu, TPM_RETURNCMD, 100, 100, 0, HWND::null(), 0),
                0
            );
            assert_eq!(last_error(), 1400, "ERROR_INVALID_WINDOW_HANDLE");
            assert!(msgs(&log).is_empty());

            for items in [false, true] {
                if items {
                    let text = cstr(ctx, STR + 0x200, "winetest");
                    assert!(AppendMenuA(ctx, menu, 0, 1, text));
                }
                log.borrow_mut().clear();
                set_last_error(0xdead_beef);
                assert_eq!(
                    TrackPopupMenu(ctx, menu, TPM_RETURNCMD, 100, 100, 0, hwnd, 0),
                    0
                );
                assert_eq!(last_error(), 0);
                let want = if items { dismissed } else { dismissed_empty };
                assert_eq!(*log.borrow(), want(hwnd.to_raw(), menu));
                if !items {
                    // test_emptypopup (3936): FALSE even without TPM_RETURNCMD.
                    log.borrow_mut().clear();
                    assert_eq!(TrackPopupMenu(ctx, menu, 0, 100, 100, 0, hwnd, 0), 0);
                    assert_eq!(*log.borrow(), dismissed_empty(hwnd.to_raw(), menu));
                }
            }
            // Without TPM_RETURNCMD, track_menu's end returns TRUE.
            log.borrow_mut().clear();
            assert_eq!(TrackPopupMenu(ctx, menu, 0, 100, 100, 0, hwnd, 0), 1);
            assert_eq!(*log.borrow(), dismissed(hwnd.to_raw(), menu));
        },
    );
}

/// NtUserTrackPopupMenuEx with TPM_NONOTIFY: only WM_SETCURSOR (init_tracking), WM_MENUSELECT
/// (track_menu's end) and WM_EXITMENULOOP (exit_tracking) reach the owner.
#[test]
fn track_popup_menu_no_notify() {
    in_own_process(
        concat!(module_path!(), "::track_popup_menu_no_notify"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (hwnd, log) = window(ctx);
            let h = hwnd.to_raw();
            let menu = CreatePopupMenu(ctx);
            // An item: an empty popup takes track_menu's early FALSE (dismissed_empty).
            let text = cstr(ctx, STR + 0x200, "item");
            assert!(AppendMenuA(ctx, menu, 0, 1, text));
            assert_eq!(
                TrackPopupMenu(ctx, menu, TPM_NONOTIFY | TPM_RETURNCMD, 0, 0, 0, hwnd, 0),
                0
            );
            assert_eq!(
                *log.borrow(),
                vec![
                    (h, 0x0020, h, 2),
                    (h, 0x011f, 0xffff_0000, 0),
                    (h, 0x0212, 1, 0)
                ]
            );
        },
    );
}

/// The legacy host window (no WndInfo) is a window to TrackPopupMenu, and its class
/// procedure gets the owner's messages, as DispatchMessage reaches it.
#[test]
fn track_popup_menu_host_window_owner() {
    in_own_process(
        concat!(module_path!(), "::track_popup_menu_host_window_owner"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (_, log) = class(ctx);
            let host = HWND::from_raw(1);
            crate::user32::state().create_host_window(host, "track", 0, 0, 64, 64);
            let menu = CreatePopupMenu(ctx);
            // An item: an empty popup takes track_menu's early FALSE (dismissed_empty).
            let text = cstr(ctx, STR + 0x200, "item");
            assert!(AppendMenuA(ctx, menu, 0, 1, text));
            log.borrow_mut().clear();
            assert_eq!(TrackPopupMenu(ctx, menu, 0, 0, 0, 0, host, 0), 1);
            assert_eq!(*log.borrow(), dismissed(1, menu));
        },
    );
}

/// dlls/user32/menu.c SetMenuItemBitmaps: a handle that isn't a bitmap fails first with
/// ERROR_INVALID_PARAMETER (win32u/menu.c NtUserSetMenuItemInfo's check; Wine's
/// test_SetMenuItemBitmaps 4431-4432); no such item fails (get_menu_item_info:
/// ERROR_MENU_ITEM_NOT_FOUND). Otherwise TRUE. The MF_USECHECKBITMAPS it adds is masked off
/// by set_menu_item_info's MENUITEMINFO_STATE_MASK (menu.c), so the item's state, checked
/// here, is unchanged.
#[test]
fn set_menu_item_bitmaps() {
    in_own_process(concat!(module_path!(), "::set_menu_item_bitmaps"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreatePopupMenu(ctx);
        let text = cstr(ctx, STR, "item");
        assert!(AppendMenuA(ctx, menu, MF_CHECKED, 7, text));
        let bmp = crate::gdi32::CreateBitmap(ctx, 8, 8, 1, 1, 0).to_raw();
        set_last_error(0xdeadbeef);
        assert!(!SetMenuItemBitmaps(ctx, menu, 7, 0, 0x1234, 0));
        assert_eq!(last_error(), 87);
        set_last_error(0xdeadbeef);
        assert!(!SetMenuItemBitmaps(ctx, menu, 7, 0, 0, 0x1234));
        assert_eq!(last_error(), 87);
        set_last_error(0);
        assert!(!SetMenuItemBitmaps(ctx, menu, 8, 0, bmp, 0));
        assert_eq!(last_error(), 1456);
        set_last_error(0);
        assert!(!SetMenuItemBitmaps(ctx, menu, 1, MF_BYPOSITION, bmp, 0));
        assert_eq!(last_error(), 1456);
        assert!(!SetMenuItemBitmaps(ctx, 0x77, 0, MF_BYPOSITION, bmp, 0));

        let before = GetMenuState(ctx, menu, 7, 0);
        assert_eq!(before, MF_CHECKED);
        assert!(SetMenuItemBitmaps(ctx, menu, 7, 0, bmp, 0));
        assert_eq!(GetMenuState(ctx, menu, 7, 0), before);
        assert!(SetMenuItemBitmaps(ctx, menu, 0, MF_BYPOSITION, 0, bmp));
        assert_eq!(GetMenuState(ctx, menu, 7, 0), before);
        assert!(SetMenuItemBitmaps(ctx, menu, 7, 0, 0, 0));
        assert_eq!(GetMenuState(ctx, menu, 7, 0), before);
    });
}

/// Wine's test_menu_trackagain (menu.c 3575-3578): TrackPopupMenu of the same menu from the
/// owner's WM_ENTERMENULOOP fails with ERROR_POPUP_ALREADY_ACTIVE (NtUserTrackPopupMenuEx:
/// the menu's popup window exists) instead of recursing; the outer call goes on, and once it
/// returns the menu can be tracked again.
#[test]
fn track_again_from_entermenuloop() {
    in_own_process(
        concat!(module_path!(), "::track_again_from_entermenuloop"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (hwnd, _log) = window(ctx);
            let menu = CreatePopupMenu(ctx);
            let text = cstr(ctx, STR, "item");
            assert!(AppendMenuA(ctx, menu, 0, 1, text));
            let inner: Rc<RefCell<Vec<(u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
            let got = inner.clone();
            // (A depth bound, so the old code's recursion ends and the assert reports it.)
            let depth = Rc::new(std::cell::Cell::new(0u32));
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = 0;
                    if a[1] == 0x0211 && depth.get() < 3 {
                        depth.set(depth.get() + 1);
                        set_last_error(0xdeadbeef);
                        let r = TrackPopupMenu(ctx, menu, 0, 100, 100, 0, HWND::from_raw(a[0]), 0);
                        got.borrow_mut().push((r, last_error()));
                        depth.set(depth.get() - 1);
                        ctx.cpu.regs.eax = 0;
                    }
                }))
            });
            assert_eq!(TrackPopupMenu(ctx, menu, 0, 100, 100, 0, hwnd, 0), 1);
            assert_eq!(*inner.borrow(), [(0, 1446)]);
            // Not active any more: a second top-level call nests once more, refused again.
            assert_eq!(TrackPopupMenu(ctx, menu, 0, 100, 100, 0, hwnd, 0), 1);
            assert_eq!(inner.borrow().len(), 2);
            assert_eq!(inner.borrow()[1], (0, 1446));
        },
    );
}
