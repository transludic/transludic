// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
//! Menus against Wine: ported checks of dlls/user32/tests/menu.c, and expected values taken from
//! Wine's implementation (dlls/win32u/menu.c, dlls/user32/menu.c), cited per test. Never from
//! this implementation's own output.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const MF_GRAYED: u32 = 0x1;
const MF_DISABLED: u32 = 0x2;
const MF_CHECKED: u32 = 0x8;
const MF_POPUP: u32 = 0x10;
const MF_HILITE: u32 = 0x80;
const MF_BYPOSITION: u32 = 0x400;
const MF_SEPARATOR: u32 = 0x800;
const MF_DEFAULT: u32 = 0x1000;
const MF_STRING: u32 = 0;
const MF_BYCOMMAND: u32 = 0;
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

// provenance: wine-data dlls/user32/tests/menu.c test_menu_flags (LGPL-2.1-or-later)
/// Wine: dlls/user32/tests/menu.c test_menu_flags: AppendMenu, InsertMenu and ModifyMenu keep
/// MF_HILITE and drop MF_DEFAULT.
#[test]
fn menu_flags() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(concat!(module_path!(), "::menu_flags"), menu_flags_body);
}

fn menu_flags_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let menu = CreateMenu(ctx);
    let popup = CreatePopupMenu(ctx);
    let name = s(ctx, STR, "Popup");
    assert!(AppendMenuA(ctx, menu, MF_POPUP | MF_STRING, popup, name));
    let i1 = s(ctx, STR + 0x20, "Item 1");
    let i2 = s(ctx, STR + 0x40, "Item 2");
    let i3 = s(ctx, STR + 0x60, "Item 3");
    assert!(AppendMenuA(
        ctx,
        popup,
        MF_STRING | MF_HILITE | MF_DEFAULT,
        101,
        i1
    ));
    assert!(InsertMenuA(
        ctx,
        popup,
        1,
        MF_BYPOSITION | MF_STRING | MF_HILITE | MF_DEFAULT,
        102,
        i2
    ));
    assert!(AppendMenuA(ctx, popup, MF_STRING, 103, i3));
    assert!(ModifyMenuA(
        ctx,
        popup,
        2,
        MF_BYPOSITION | MF_STRING | MF_HILITE | MF_DEFAULT,
        103,
        i3
    ));
    for pos in 0..3 {
        let st = GetMenuState(ctx, popup, pos, MF_BYPOSITION);
        assert_ne!(st & MF_HILITE, 0, "{pos}");
        assert_eq!(st & MF_DEFAULT, 0, "{pos}");
    }
    assert!(DestroyMenu(ctx, menu));
}

// provenance: wine-informed dlls/win32u/menu.c (LGPL-2.1-or-later)
/// Items by position and by command. Wine: dlls/win32u/menu.c find_menu_item (by command, the
/// popups are searched depth first), get_menu_state (a popup's: its item count << 8 with its
/// state and type's low byte), NtUserGetMenuItemID (-1 for a popup), get_sub_menu, and
/// get_menu_item_count (-1 for a handle that isn't a menu).
#[test]
fn items_and_state() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::items_and_state"),
        items_and_state_body,
    );
}

fn items_and_state_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let bar = CreateMenu(ctx);
    let file = CreatePopupMenu(ctx);
    let open = s(ctx, STR, "Open");
    let quit = s(ctx, STR + 0x10, "Quit");
    let name = s(ctx, STR + 0x20, "File");
    assert!(AppendMenuA(ctx, file, MF_STRING, 10, open));
    assert!(AppendMenuA(ctx, file, MF_SEPARATOR, 0, 0));
    assert!(AppendMenuA(ctx, file, MF_STRING | MF_GRAYED, 11, quit));
    assert!(AppendMenuA(ctx, bar, MF_POPUP, file, name));

    assert_eq!(GetMenuItemCount(ctx, bar), 1);
    assert_eq!(GetMenuItemCount(ctx, file), 3);
    set_last_error(0xdead_beef);
    assert_eq!(GetMenuItemCount(ctx, 0x1234), -1);
    assert_eq!(last_error(), 1401); // ERROR_INVALID_MENU_HANDLE
    assert!(IsMenu(ctx, file));
    assert!(!IsMenu(ctx, 0x1234));

    assert_eq!(GetSubMenu(ctx, bar, 0), file);
    assert_eq!(GetSubMenu(ctx, file, 0), 0);
    assert_eq!(GetSubMenu(ctx, bar, 5), 0);
    assert_eq!(GetMenuItemID(ctx, bar, 0), u32::MAX);
    assert_eq!(GetMenuItemID(ctx, file, 2), 11);
    assert_eq!(GetMenuItemID(ctx, file, 3), u32::MAX);

    // A popup: 3 items, MF_POPUP; a separator is grayed and disabled; by command through the
    // bar finds the popup's item.
    assert_eq!(
        GetMenuState(ctx, bar, 0, MF_BYPOSITION),
        (3 << 8) | MF_POPUP
    );
    assert_eq!(
        GetMenuState(ctx, file, 1, MF_BYPOSITION),
        MF_SEPARATOR | MF_GRAYED | MF_DISABLED
    );
    assert_eq!(GetMenuState(ctx, bar, 11, MF_BYCOMMAND), MF_GRAYED);
    assert_eq!(GetMenuState(ctx, bar, 99, MF_BYCOMMAND), u32::MAX);
    assert!(DestroyMenu(ctx, bar));
    assert!(!IsMenu(ctx, file)); // (its popups go with it)
    assert!(!DestroyMenu(ctx, bar));
}

// provenance: wine-informed dlls/win32u/menu.c NtUserCheckMenuItem (LGPL-2.1-or-later)
/// Wine: dlls/win32u/menu.c NtUserCheckMenuItem (the previous MF_CHECKED; -1 for no item) and
/// NtUserEnableMenuItem (the previous MF_GRAYED | MF_DISABLED; -1 for no item).
#[test]
fn check_and_enable() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::check_and_enable"),
        check_and_enable_body,
    );
}

fn check_and_enable_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let m = CreatePopupMenu(ctx);
    let a = s(ctx, STR, "A");
    assert!(AppendMenuA(ctx, m, MF_STRING, 7, a));
    assert_eq!(CheckMenuItem(ctx, m, 7, MF_CHECKED), 0);
    assert_eq!(CheckMenuItem(ctx, m, 7, MF_CHECKED), MF_CHECKED);
    assert_eq!(
        GetMenuState(ctx, m, 7, MF_BYCOMMAND) & MF_CHECKED,
        MF_CHECKED
    );
    assert_eq!(CheckMenuItem(ctx, m, 0, MF_BYPOSITION), MF_CHECKED);
    assert_eq!(GetMenuState(ctx, m, 7, MF_BYCOMMAND) & MF_CHECKED, 0);
    assert_eq!(CheckMenuItem(ctx, m, 8, MF_CHECKED), u32::MAX);

    assert_eq!(EnableMenuItem(ctx, m, 7, MF_GRAYED), 0);
    assert_eq!(EnableMenuItem(ctx, m, 7, MF_DISABLED), MF_GRAYED);
    assert_eq!(GetMenuState(ctx, m, 7, MF_BYCOMMAND), MF_DISABLED);
    assert_eq!(EnableMenuItem(ctx, m, 0, MF_BYPOSITION), MF_DISABLED);
    assert_eq!(EnableMenuItem(ctx, m, 9, 0), u32::MAX);
    assert!(DestroyMenu(ctx, m));
}

// provenance: wine-informed dlls/win32u/menu.c get_menu_item_info (LGPL-2.1-or-later)
/// GetMenuString (Wine: dlls/win32u/menu.c get_menu_item_info, MIIM_STRING): cch - 1
/// characters and a NUL, the length copied; no buffer: the text's length; a separator: 0.
/// RemoveMenu keeps a popup's menu, DeleteMenu destroys it (NtUserRemoveMenu,
/// NtUserDeleteMenu).
#[test]
fn strings_remove_delete() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::strings_remove_delete"),
        strings_remove_delete_body,
    );
}

fn strings_remove_delete_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let m = CreateMenu(ctx);
    let t = s(ctx, STR, "Settings");
    assert!(AppendMenuA(ctx, m, MF_STRING, 5, t));
    assert!(AppendMenuA(ctx, m, MF_SEPARATOR, 0, 0));
    let buf = STR + 0x100;
    assert_eq!(GetMenuStringA(ctx, m, 5, buf, 32, MF_BYCOMMAND), 8);
    assert_eq!(ctx.memory.read::<[u8; 9]>(buf), *b"Settings\0");
    assert_eq!(GetMenuStringA(ctx, m, 0, buf, 4, MF_BYPOSITION), 3);
    assert_eq!(ctx.memory.read::<[u8; 4]>(buf), *b"Set\0");
    assert_eq!(GetMenuStringA(ctx, m, 0, 0, 0, MF_BYPOSITION), 8);
    assert_eq!(GetMenuStringA(ctx, m, 1, buf, 32, MF_BYPOSITION), 0);
    assert_eq!(GetMenuStringW(ctx, m, 5, buf, 32, MF_BYCOMMAND), 8);
    assert_eq!(ctx.memory.read::<[u16; 2]>(buf), [b'S' as u16, b'e' as u16]);

    let p1 = CreatePopupMenu(ctx);
    let p2 = CreatePopupMenu(ctx);
    assert!(AppendMenuA(ctx, m, MF_POPUP, p1, t));
    assert!(AppendMenuA(ctx, m, MF_POPUP, p2, t));
    assert!(RemoveMenu(ctx, m, 2, MF_BYPOSITION));
    assert!(IsMenu(ctx, p1));
    assert!(DeleteMenu(ctx, m, 2, MF_BYPOSITION));
    assert!(!IsMenu(ctx, p2));
    assert_eq!(GetMenuItemCount(ctx, m), 2);
    assert!(DeleteMenu(ctx, m, 5, MF_BYCOMMAND));
    assert!(!DeleteMenu(ctx, m, 5, MF_BYCOMMAND));
    assert_eq!(GetMenuItemCount(ctx, m), 1);
}

// provenance: wine-informed dlls/user32/menu.c LoadMenuIndirectW (LGPL-2.1-or-later)
/// LoadMenuIndirect of a standard template (Wine: dlls/user32/menu.c LoadMenuIndirectW,
/// MENU_ParseResource): items in order, popups made popup menus, an empty name a separator,
/// MF_END closing each level; an extended (version 1) template isn't read here (0).
#[test]
fn load_menu_indirect() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::load_menu_indirect"),
        load_menu_indirect_body,
    );
}

fn load_menu_indirect_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    // version 0, offset 0; POPUP "&File" { "&New" 100; separator; "E&xit" 101 (END) };
    // "&Help" 200 (END).
    let mut w: Vec<u16> = vec![0, 0];
    let name = |w: &mut Vec<u16>, s: &str| {
        w.extend(s.encode_utf16());
        w.push(0);
    };
    w.push(0x10);
    name(&mut w, "&File");
    w.extend([0, 100]);
    name(&mut w, "&New");
    w.extend([0, 0]);
    name(&mut w, "");
    w.extend([0x80, 101]);
    name(&mut w, "E&xit");
    w.extend([0x80, 200]);
    name(&mut w, "&Help");
    let at = STR + 0x200;
    for (i, c) in w.iter().enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, *c);
    }
    let m = LoadMenuIndirectA(ctx, at);
    assert_ne!(m, 0);
    assert_eq!(GetMenuItemCount(ctx, m), 2);
    let file = GetSubMenu(ctx, m, 0);
    assert_ne!(file, 0);
    assert_eq!(GetMenuItemCount(ctx, file), 3);
    assert_eq!(GetMenuItemID(ctx, file, 0), 100);
    assert_eq!(
        GetMenuState(ctx, file, 1, MF_BYPOSITION),
        MF_SEPARATOR | MF_GRAYED | MF_DISABLED
    );
    assert_eq!(GetMenuItemID(ctx, file, 2), 101);
    assert_eq!(GetMenuItemID(ctx, m, 1), 200);
    let buf = STR + 0x400;
    assert_eq!(GetMenuStringA(ctx, m, 200, buf, 16, MF_BYCOMMAND), 5);
    assert_eq!(ctx.memory.read::<[u8; 6]>(buf), *b"&Help\0");
    assert_eq!(GetMenuState(ctx, m, 0, MF_BYPOSITION), (3 << 8) | MF_POPUP);

    ctx.memory.write::<[u16; 2]>(at, [1, 4]);
    assert_eq!(LoadMenuIndirectA(ctx, at), 0);
}

// provenance: wine-informed dlls/win32u/menu.c NtUserSetMenu (LGPL-2.1-or-later)
/// SetMenu/GetMenu (Wine: dlls/win32u/menu.c set_window_menu: a handle that isn't a menu, or a
/// child window, FALSE; the menu is the window's GWLP_ID) and DrawMenuBar (NtUserDrawMenuBar:
/// FALSE for a handle that isn't a window, else TRUE).
#[test]
fn window_menu() {
    in_own_process(concat!(module_path!(), "::window_menu"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let class = s(ctx, STR, "static");
        let mk = |ctx: &mut Context, style: u32, parent: u32| {
            CreateWindowExA(
                ctx,
                0,
                Ptr::new(class),
                Ptr::new(0),
                style,
                0,
                0,
                CW::from_abi(10),
                CW::from_abi(10),
                HWND::from_raw(parent),
                0,
                0x40_0000,
                Ptr::new(0),
            )
        };
        let top = mk(ctx, 0x8000_0000, 0);
        let child = mk(ctx, 0x4000_0000, top.to_raw());
        let m = CreateMenu(ctx);
        assert_eq!(GetMenu(ctx, top), 0);
        assert!(SetMenu(ctx, top, m));
        assert_eq!(GetMenu(ctx, top), m);
        assert!(!SetMenu(ctx, top, 0x1234));
        assert_eq!(GetMenu(ctx, top), m);
        assert!(!SetMenu(ctx, child, m));
        assert!(SetMenu(ctx, top, 0));
        assert_eq!(GetMenu(ctx, top), 0);
        assert!(DrawMenuBar(ctx, top));
        assert!(DrawMenuBar(ctx, child));
        assert!(!DrawMenuBar(ctx, HWND::from_raw(0xdead_beef)));
    });
}
