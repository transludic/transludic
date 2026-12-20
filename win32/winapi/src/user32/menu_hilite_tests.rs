//! HiliteMenuItem, CheckMenuRadioItem and TrackPopupMenuEx (issues 1440, 1441; The Longest
//! Journey's LoadIconA and LoadMenuA are blocked by their menu.c checks). Expected values: Wine's
//! dlls/user32/tests/menu.c (test_menu_hilitemenuitem, whose todo_wine rows are Windows'
//! behaviour; test_CheckMenuRadioItem; test_menu_trackpopupmenu's TrackPopupMenuEx pass), ported
//! below with attribution, and dlls/win32u/menu.c check_menu_radio_item and
//! NtUserTrackPopupMenuEx. Never this implementation's output.
// Test code ported from Wine (dlls/user32/tests/menu.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const MF_CHECKED: u32 = 0x8;
const MF_POPUP: u32 = 0x10;
const MF_HILITE: u32 = 0x80;
const MF_UNHILITE: u32 = 0;
const MFT_RADIOCHECK: u32 = 0x200;
const MF_BYPOSITION: u32 = 0x400;
const MF_STRING: u32 = 0;
const MF_BYCOMMAND: u32 = 0;
const TPM_RETURNCMD: u32 = 0x100;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_INVALID_MENU_HANDLE: u32 = 1401;
const STR: u32 = 0x1_0000;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn s(ctx: &mut Context, at: u32, text: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, text.as_bytes());
    ctx.memory.write::<u8>(at + text.len() as u32, 0);
    at
}

fn top_window(ctx: &mut Context) -> HWND {
    let class = s(ctx, STR, "static");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        0x00cf_0000, // WS_OVERLAPPEDWINDOW
        0,
        0,
        CW::from_abi(400),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// A menu bar with one popup holding items 101, 102 and 103 (test_menu_hilitemenuitem's).
fn hilite_menus(ctx: &mut Context) -> (u32, u32) {
    let menu = CreateMenu(ctx);
    let popup = CreatePopupMenu(ctx);
    let name = s(ctx, STR + 0x20, "Popup");
    assert!(AppendMenuA(ctx, menu, MF_POPUP | MF_STRING, popup, name));
    for (i, id) in [101, 102, 103].into_iter().enumerate() {
        let text = s(
            ctx,
            STR + 0x40 + 0x20 * i as u32,
            &format!("Item {}", i + 1),
        );
        assert!(AppendMenuA(ctx, popup, MF_STRING, id, text));
    }
    (menu, popup)
}

fn hilited(ctx: &mut Context, popup: u32, pos: u32) -> bool {
    GetMenuState(ctx, popup, pos, MF_BYPOSITION) & MF_HILITE != 0
}

// provenance: wine-data dlls/user32/tests/menu.c test_menu_hilitemenuitem (LGPL-2.1-or-later)
/// Wine: dlls/user32/tests/menu.c test_menu_hilitemenuitem (2700-2800; its todo_wine rows are
/// Windows'): no window or no menu fails (ERROR_INVALID_WINDOW_HANDLE / _MENU_HANDLE on NT);
/// with neither MF_HILITE nor a found item the call still succeeds and hilites nothing;
/// MF_HILITE / MF_UNHILITE set and clear the item's MF_HILITE, by position or by command,
/// leaving the last error alone.
#[test]
fn hilite_menu_item() {
    in_own_process(concat!(module_path!(), "::hilite_menu_item"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = top_window(ctx);
        let (menu, popup) = hilite_menus(ctx);
        assert!(SetMenu(ctx, hwnd, menu));

        set_last_error(0xdeadbeef);
        assert!(!HiliteMenuItem(
            ctx,
            HWND::null(),
            popup,
            1,
            MF_HILITE | MF_BYPOSITION
        ));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        set_last_error(0xdeadbeef);
        assert!(!HiliteMenuItem(ctx, hwnd, 0, 1, MF_HILITE | MF_BYPOSITION));
        assert_eq!(last_error(), ERROR_INVALID_MENU_HANDLE);
        assert!(!hilited(ctx, popup, 1));

        set_last_error(0xdeadbeef);
        assert!(HiliteMenuItem(ctx, hwnd, popup, 1, MF_BYPOSITION), "2734");
        assert_eq!(last_error(), 0xdeadbeef);
        assert!(!hilited(ctx, popup, 1));
        // By command 1: no such item, and still TRUE on Windows (2745's todo_wine).
        assert!(HiliteMenuItem(ctx, hwnd, popup, 1, MF_HILITE), "2745");
        assert_eq!(last_error(), 0xdeadbeef);
        assert!(!hilited(ctx, popup, 1));

        assert!(
            HiliteMenuItem(ctx, hwnd, popup, 1, MF_HILITE | MF_BYPOSITION),
            "2757"
        );
        assert_eq!(last_error(), 0xdeadbeef);
        assert!(hilited(ctx, popup, 1), "2764");
        assert!(
            HiliteMenuItem(ctx, hwnd, popup, 1, MF_UNHILITE | MF_BYPOSITION),
            "2771"
        );
        assert!(!hilited(ctx, popup, 1));

        assert!(
            HiliteMenuItem(ctx, hwnd, popup, 103, MF_HILITE | MF_BYCOMMAND),
            "2782"
        );
        assert!(hilited(ctx, popup, 2), "2789");
        assert!(
            HiliteMenuItem(ctx, hwnd, popup, 103, MF_UNHILITE | MF_BYCOMMAND),
            "2796"
        );
        assert!(!hilited(ctx, popup, 2));
        assert_eq!(last_error(), 0xdeadbeef);
    });
}

// provenance: wine-data dlls/user32/tests/menu.c test_CheckMenuRadioItem (LGPL-2.1-or-later)
/// Wine: dlls/user32/tests/menu.c test_CheckMenuRadioItem, on a menu built like its resource
/// (item 100, then a popup with 200..202), and win32u/menu.c check_menu_radio_item: the checked
/// item gets MFT_RADIOCHECK and MFS_CHECKED; the others in the range lose MFS_CHECKED but keep
/// MFT_RADIOCHECK; items on another menu than the range's first are skipped; FALSE when the
/// checked one isn't reached.
#[test]
fn check_menu_radio_item() {
    in_own_process(concat!(module_path!(), "::check_menu_radio_item"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreateMenu(ctx);
        let popup = CreatePopupMenu(ctx);
        let t = s(ctx, STR + 0x20, "x");
        assert!(AppendMenuA(ctx, menu, MF_STRING, 100, t));
        assert!(AppendMenuA(ctx, menu, MF_POPUP | MF_STRING, popup, t));
        for id in [200, 201, 202] {
            assert!(AppendMenuA(ctx, popup, MF_STRING, id, t));
        }
        let state = |ctx: &mut Context, id: u32| GetMenuState(ctx, menu, id, MF_BYCOMMAND);

        assert!(
            CheckMenuRadioItem(ctx, menu, 100, 100, 100, MF_BYCOMMAND),
            "2891"
        );
        assert_eq!(state(ctx, 100), MFT_RADIOCHECK | MF_CHECKED);
        assert!(!CheckMenuRadioItem(
            ctx,
            menu,
            100,
            100,
            u32::MAX,
            MF_BYCOMMAND
        ));
        assert_eq!(state(ctx, 100), MFT_RADIOCHECK);

        // 100 (the first found) is on the bar, 202 on the popup: skipped, FALSE.
        assert!(!CheckMenuRadioItem(ctx, menu, 0, 300, 202, MF_BYCOMMAND));
        assert_eq!(state(ctx, 202), 0);
        assert!(
            CheckMenuRadioItem(ctx, menu, 200, 300, 202, MF_BYCOMMAND),
            "2909"
        );
        assert_eq!(state(ctx, 202), MFT_RADIOCHECK | MF_CHECKED);
        assert_eq!(state(ctx, 200), 0);

        // By position on the popup: 0..2, checking 1.
        assert!(CheckMenuRadioItem(ctx, popup, 0, 2, 1, MF_BYPOSITION));
        assert_eq!(state(ctx, 201), MFT_RADIOCHECK | MF_CHECKED);
        assert_eq!(state(ctx, 202), MFT_RADIOCHECK);
    });
}

// provenance: wine-data dlls/user32/tests/menu.c test_menu_trackpopupmenu (LGPL-2.1-or-later)
/// Wine: dlls/user32/tests/menu.c test_menu_trackpopupmenu's TrackPopupMenuEx pass (3505-3552)
/// and win32u/menu.c NtUserTrackPopupMenuEx: a bad menu fails with ERROR_INVALID_MENU_HANDLE, no
/// owner window with ERROR_INVALID_WINDOW_HANDLE; with both, TPM_RETURNCMD gives 0 (dismissed).
#[test]
fn track_popup_menu_ex() {
    in_own_process(concat!(module_path!(), "::track_popup_menu_ex"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = top_window(ctx);
        let menu = CreatePopupMenu(ctx);
        set_last_error(0xdeadbeef);
        assert_eq!(
            TrackPopupMenuEx(ctx, menu + 0x100, TPM_RETURNCMD, 100, 100, hwnd, 0),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_MENU_HANDLE);
        set_last_error(0xdeadbeef);
        assert_eq!(
            TrackPopupMenuEx(ctx, menu, TPM_RETURNCMD, 100, 100, HWND::null(), 0),
            0
        );
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE, "3516");
        set_last_error(0xdeadbeef);
        assert_eq!(
            TrackPopupMenuEx(ctx, menu, TPM_RETURNCMD, 100, 100, hwnd, 0),
            0
        );
        assert_eq!(last_error(), 0);
    });
}

// provenance: wine-data dlls/user32/tests/menu.c test_menu_add_string (LGPL-2.1-or-later)
/// Wine: dlls/user32/tests/menu.c test_menu_add_string (3241) and dlls/user32/menu.c
/// MENU_mnu2mnuii / win32u/menu.c is_menu (issue 1434): MF_POPUP with an id that isn't a menu
/// still succeeds but IsMenu sets ERROR_INVALID_MENU_HANDLE; without MF_POPUP the id isn't
/// checked and the last error stays; IsMenu itself sets it for a non-menu.
#[test]
fn popup_id_not_a_menu() {
    in_own_process(concat!(module_path!(), "::popup_id_not_a_menu"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu = CreatePopupMenu(ctx);
        let t = s(ctx, STR, "x");
        set_last_error(0xdeadbeef);
        assert!(AppendMenuA(ctx, menu, MF_STRING, 0xdeadbeef, t));
        assert_eq!(last_error(), 0xdeadbeef);
        assert!(
            AppendMenuA(ctx, menu, MF_POPUP | MF_STRING, 0xdeadbeef, t),
            "3241"
        );
        assert_eq!(last_error(), ERROR_INVALID_MENU_HANDLE);
        set_last_error(0xdeadbeef);
        assert!(!IsMenu(ctx, 0x1234));
        assert_eq!(last_error(), ERROR_INVALID_MENU_HANDLE);
        set_last_error(0xdeadbeef);
        assert!(IsMenu(ctx, menu));
        assert_eq!(last_error(), 0xdeadbeef);
    });
}
