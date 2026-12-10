//! TrackPopupMenu and SetMenuItemBitmaps. Expected values come from Wine's test
//! (dlls/user32/tests/menu.c test_menu_trackpopupmenu) and implementation
//! (dlls/win32u/menu.c NtUserTrackPopupMenuEx, init_tracking, exit_tracking;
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
const MF_USECHECKBITMAPS: u32 = 0x200;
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

/// A window of a class whose procedure is CALLBACK_4, logging (msg, wParam, lParam).
fn window(ctx: &mut Context) -> (HWND, Rc<RefCell<Vec<(u32, u32, u32)>>>) {
    let name = cstr(ctx, STR, "TrackClass");
    let wcx = STR + 0x100;
    ctx.memory.write::<[u32; 12]>(
        wcx,
        [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0],
    );
    assert_ne!(RegisterClassExA(ctx, wcx), 0);
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            l.borrow_mut().push((a[1], a[2], a[3]));
            // TRUE to WM_NCCREATE so the window is made; 0 otherwise.
            ctx.cpu.regs.eax = u32::from(a[1] == 0x0081);
        }))
    });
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
            let msgs = |log: &Rc<RefCell<Vec<(u32, u32, u32)>>>| {
                log.borrow().iter().map(|m| m.0).collect::<Vec<_>>()
            };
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
                // init_tracking, WM_INITMENUPOPUP, exit_tracking (win32u/menu.c).
                assert_eq!(
                    *log.borrow(),
                    vec![
                        (0x0211, 1, 0),
                        (0x0020, hwnd.to_raw(), 2),
                        (0x0116, menu, 0),
                        (0x0117, menu, 0),
                        (0x0212, 1, 0),
                        (0x0125, menu, 0),
                    ]
                );
            }
        },
    );
}

/// NtUserTrackPopupMenuEx with TPM_NONOTIFY: only WM_SETCURSOR (init_tracking) and
/// WM_EXITMENULOOP (exit_tracking) reach the owner.
#[test]
fn track_popup_menu_no_notify() {
    in_own_process(
        concat!(module_path!(), "::track_popup_menu_no_notify"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (hwnd, log) = window(ctx);
            let menu = CreatePopupMenu(ctx);
            assert_eq!(TrackPopupMenu(ctx, menu, TPM_NONOTIFY, 0, 0, 0, hwnd, 0), 0);
            assert_eq!(
                *log.borrow(),
                vec![(0x0020, hwnd.to_raw(), 2), (0x0212, 1, 0)]
            );
        },
    );
}

/// dlls/user32/menu.c SetMenuItemBitmaps: no such item fails (get_menu_item_info:
/// ERROR_MENU_ITEM_NOT_FOUND); a bitmap sets MF_USECHECKBITMAPS in the item's state
/// (GetMenuState shows it), none clears it.
#[test]
fn set_menu_item_bitmaps() {
    in_own_process(concat!(module_path!(), "::set_menu_item_bitmaps"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreatePopupMenu(ctx);
        let text = cstr(ctx, STR, "item");
        assert!(AppendMenuA(ctx, menu, 0, 7, text));
        set_last_error(0);
        assert!(!SetMenuItemBitmaps(ctx, menu, 8, 0, 0x1234, 0));
        assert_eq!(last_error(), 1456);
        assert!(!SetMenuItemBitmaps(ctx, menu, 1, MF_BYPOSITION, 0x1234, 0));
        assert!(!SetMenuItemBitmaps(ctx, 0x77, 0, MF_BYPOSITION, 0x1234, 0));

        assert!(SetMenuItemBitmaps(ctx, menu, 7, 0, 0x1234, 0));
        assert_eq!(
            GetMenuState(ctx, menu, 7, 0) & MF_USECHECKBITMAPS,
            MF_USECHECKBITMAPS
        );
        assert!(SetMenuItemBitmaps(ctx, menu, 0, MF_BYPOSITION, 0, 0x5678));
        assert_eq!(
            GetMenuState(ctx, menu, 7, 0) & MF_USECHECKBITMAPS,
            MF_USECHECKBITMAPS
        );
        assert!(SetMenuItemBitmaps(ctx, menu, 7, 0, 0, 0));
        assert_eq!(GetMenuState(ctx, menu, 7, 0) & MF_USECHECKBITMAPS, 0);
    });
}
